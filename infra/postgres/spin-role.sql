-- Run as the database provisioning owner after migrations.
-- Set login credentials separately using your secret provisioning workflow.
DO $role$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'pdf_editor_spin') THEN
        CREATE ROLE pdf_editor_spin NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE
            NOINHERIT NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 10;
    END IF;
    EXECUTE format('GRANT CONNECT ON DATABASE %I TO pdf_editor_spin', current_database());
END
$role$;

ALTER ROLE pdf_editor_spin NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT
    NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 10;
ALTER ROLE pdf_editor_spin SET statement_timeout = '25s';
ALTER ROLE pdf_editor_spin SET idle_in_transaction_session_timeout = '25s';

GRANT USAGE ON SCHEMA public TO pdf_editor_spin;
GRANT SELECT (id, email, email_verified_at, display_name, mfa_required, status, token_version)
    ON users TO pdf_editor_spin;
GRANT SELECT (id, user_id, revoked_at, expires_at, idle_expires_at)
    ON sessions TO pdf_editor_spin;
GRANT SELECT, INSERT, UPDATE ON rate_limit_buckets TO pdf_editor_spin;
