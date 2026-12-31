-- Common session mutations for the native and WASI PostgreSQL adapters.
-- These functions execute with the caller's existing table privileges.
-- Account locks are acquired before session locks. A VOLATILE function under
-- READ COMMITTED observes fresh state at each internal statement, including
-- sessions rotated while a concurrent request was waiting for the account lock.

CREATE FUNCTION public.auth_lock_actor(p_session uuid, p_user uuid, p_version integer)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    PERFORM 1 FROM public.users u
    WHERE u.id = p_user AND u.status = 'active' AND u.token_version = p_version
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    PERFORM 1 FROM public.sessions s
    WHERE s.id = p_session AND s.user_id = p_user AND s.revoked_at IS NULL
      AND s.expires_at > clock_timestamp() AND s.idle_expires_at > clock_timestamp()
    FOR NO KEY UPDATE;
    RETURN FOUND;
END;
$$;

CREATE FUNCTION public.auth_rotate_session(
    p_old_session uuid, p_user uuid, p_version integer,
    p_old_token bytea, p_old_csrf bytea,
    p_new_session uuid, p_new_token bytea, p_new_csrf bytea,
    p_expires timestamptz, p_idle_expires timestamptz,
    p_audit uuid, p_ip text, p_agent text
)
RETURNS TABLE (id uuid, email text, email_verified boolean, display_name text, mfa_required boolean)
LANGUAGE plpgsql VOLATILE SECURITY INVOKER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    IF NOT public.auth_lock_actor(p_old_session, p_user, p_version) THEN
        RETURN;
    END IF;
    UPDATE public.sessions s SET revoked_at = clock_timestamp()
    WHERE s.id = p_old_session AND s.user_id = p_user
      AND s.token_hash = p_old_token AND s.csrf_token_hash = p_old_csrf
      AND s.revoked_at IS NULL AND s.expires_at > clock_timestamp() AND s.idle_expires_at > clock_timestamp();
    IF NOT FOUND THEN
        RETURN;
    END IF;
    INSERT INTO public.sessions
        (id, user_id, token_hash, csrf_token_hash, user_agent, ip_address, expires_at, idle_expires_at)
    VALUES
        (p_new_session, p_user, p_new_token, p_new_csrf, p_agent, p_ip::inet, p_expires, p_idle_expires);
    INSERT INTO public.audit_events
        (id, user_id, session_id, event_type, outcome, ip_address, user_agent)
    VALUES (p_audit, p_user, p_new_session, 'auth.refresh', 'success', p_ip::inet, p_agent);
    RETURN QUERY SELECT u.id, u.email, u.email_verified_at IS NOT NULL, u.display_name, u.mfa_required
        FROM public.users u WHERE u.id = p_user;
END;
$$;

CREATE FUNCTION public.auth_logout_session(p_token bytea, p_csrf bytea, p_audit uuid, p_ip text, p_agent text)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    revoked_id uuid;
    owner_id uuid;
BEGIN
    -- Resolve the owner without locking the session, then acquire the same
    -- account-first lock as rotation, device revocation and account deletion.
    SELECT s.user_id INTO owner_id FROM public.sessions s
    WHERE s.token_hash = p_token AND s.csrf_token_hash = p_csrf AND s.revoked_at IS NULL;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    PERFORM 1 FROM public.users u WHERE u.id = owner_id FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    UPDATE public.sessions s SET revoked_at = clock_timestamp()
    WHERE s.user_id = owner_id AND s.token_hash = p_token
      AND s.csrf_token_hash = p_csrf AND s.revoked_at IS NULL
    RETURNING s.id INTO revoked_id;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    INSERT INTO public.audit_events
        (id, user_id, session_id, event_type, outcome, ip_address, user_agent)
    VALUES (p_audit, owner_id, revoked_id, 'auth.logout', 'success', p_ip::inet, p_agent);
    RETURN true;
END;
$$;

CREATE FUNCTION public.auth_revoke_session(
    p_session uuid, p_user uuid, p_version integer, p_target uuid,
    p_audit uuid, p_ip text, p_agent text
)
RETURNS text LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    IF NOT public.auth_lock_actor(p_session, p_user, p_version) THEN
        RETURN 'unauthorized';
    END IF;
    IF p_target = p_session THEN
        RETURN 'current_session';
    END IF;
    UPDATE public.sessions s SET revoked_at = clock_timestamp()
    WHERE s.id = p_target AND s.user_id = p_user AND s.revoked_at IS NULL;
    IF NOT FOUND THEN
        RETURN 'missing';
    END IF;
    INSERT INTO public.audit_events
        (id, user_id, session_id, event_type, outcome, ip_address, user_agent)
    VALUES (p_audit, p_user, p_session, 'auth.session_revoked', 'success', p_ip::inet, p_agent);
    RETURN 'revoked';
END;
$$;

CREATE FUNCTION public.auth_revoke_other_sessions(
    p_session uuid, p_user uuid, p_version integer, p_audit uuid, p_ip text, p_agent text
)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    IF NOT public.auth_lock_actor(p_session, p_user, p_version) THEN
        RETURN false;
    END IF;
    UPDATE public.sessions s SET revoked_at = clock_timestamp()
    WHERE s.user_id = p_user AND s.id <> p_session AND s.revoked_at IS NULL;
    INSERT INTO public.audit_events
        (id, user_id, session_id, event_type, outcome, ip_address, user_agent)
    VALUES (p_audit, p_user, p_session, 'auth.other_sessions_revoked', 'success', p_ip::inet, p_agent);
    RETURN true;
END;
$$;

CREATE FUNCTION public.auth_update_profile(
    p_session uuid, p_user uuid, p_version integer, p_name text,
    p_audit uuid, p_ip text, p_agent text
)
RETURNS TABLE (id uuid, email text, email_verified boolean, display_name text, mfa_required boolean)
LANGUAGE plpgsql VOLATILE SECURITY INVOKER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    IF NOT public.auth_lock_actor(p_session, p_user, p_version) THEN
        RETURN;
    END IF;
    UPDATE public.users u SET display_name = p_name, updated_at = now() WHERE u.id = p_user;
    INSERT INTO public.audit_events
        (id, user_id, session_id, event_type, outcome, ip_address, user_agent)
    VALUES (p_audit, p_user, p_session, 'auth.profile_updated', 'success', p_ip::inet, p_agent);
    RETURN QUERY SELECT u.id, u.email, u.email_verified_at IS NOT NULL, u.display_name, u.mfa_required
        FROM public.users u WHERE u.id = p_user;
END;
$$;
