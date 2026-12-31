use backend_core::sessions::{
    LIST_SESSIONS, REVOKE_OTHERS, REVOKE_SESSION, RevokeOutcome, SELF_REVOKE, SessionSummary,
    UPDATE_PROFILE, truncate,
};
use sqlx::{query, query_as, query_scalar};
use uuid::Uuid;

use super::crypto::{hash_password, verify_password};
use super::error::AuthError;
use super::model::{
    ChangePasswordRequest, MeResponse, PasswordConfirmationRequest, PublicUser, SessionBundle,
    SessionListResponse, UpdateProfileRequest, UserRecord,
};
use super::service::{
    AuthService, RequestContext, insert_audit, validate_display_name, validate_password,
};

impl AuthService {
    /// List every active session belonging to the authenticated user.
    pub(super) async fn list_sessions(
        &self,
        access_token: &str,
    ) -> Result<SessionListResponse, AuthError> {
        let claims = self.decode_access_token(access_token)?;
        let rows = query_as::<
            _,
            (
                Uuid,
                bool,
                Option<String>,
                Option<String>,
                i64,
                i64,
                i64,
                i64,
            ),
        >(LIST_SESSIONS)
        .bind(claims.sid)
        .bind(claims.sub)
        .bind(claims.ver)
        .fetch_all(self.database.pool())
        .await
        .map_err(AuthError::internal)?;
        if rows.is_empty() {
            return Err(AuthError::Unauthorized);
        }
        let sessions = rows
            .into_iter()
            .map(|(id, current, agent, ip, created, seen, expires, idle)| {
                SessionSummary::from_micros(id, current, agent, ip, [created, seen, expires, idle])
                    .map_err(AuthError::internal)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SessionListResponse { sessions })
    }

    /// Revoke one other session. The active session must use the logout endpoint.
    pub(super) async fn revoke_session(
        &self,
        access_token: &str,
        session_id: Uuid,
        context: RequestContext<'_>,
    ) -> Result<(), AuthError> {
        let claims = self.decode_access_token(access_token)?;
        let outcome: String = query_scalar(REVOKE_SESSION)
            .bind(claims.sid)
            .bind(claims.sub)
            .bind(claims.ver)
            .bind(session_id)
            .bind(Uuid::new_v4())
            .bind(context.ip_address)
            .bind(context.user_agent.map(|value| truncate(value, 512)))
            .fetch_one(self.database.pool())
            .await
            .map_err(AuthError::internal)?;
        match RevokeOutcome::parse(&outcome) {
            Some(RevokeOutcome::Revoked) => Ok(()),
            Some(RevokeOutcome::CurrentSession) => Err(AuthError::Validation(SELF_REVOKE)),
            Some(RevokeOutcome::Unauthorized) => Err(AuthError::Unauthorized),
            Some(RevokeOutcome::Missing) => Err(AuthError::NotFound),
            None => Err(AuthError::internal("unexpected revoke result")),
        }
    }

    /// Revoke all sessions except the one represented by the access token.
    pub(super) async fn revoke_other_sessions(
        &self,
        access_token: &str,
        context: RequestContext<'_>,
    ) -> Result<(), AuthError> {
        let claims = self.decode_access_token(access_token)?;
        let revoked: bool = query_scalar(REVOKE_OTHERS)
            .bind(claims.sid)
            .bind(claims.sub)
            .bind(claims.ver)
            .bind(Uuid::new_v4())
            .bind(context.ip_address)
            .bind(context.user_agent.map(|value| truncate(value, 512)))
            .fetch_one(self.database.pool())
            .await
            .map_err(AuthError::internal)?;
        if revoked {
            Ok(())
        } else {
            Err(AuthError::Unauthorized)
        }
    }

    /// Change the password, invalidate every existing token and create a new session.
    pub(super) async fn change_password(
        &self,
        access_token: &str,
        request: ChangePasswordRequest,
        context: RequestContext<'_>,
    ) -> Result<SessionBundle, AuthError> {
        let (_, user) = self.authenticated_user(access_token).await?;
        if !verify_password(request.current_password, user.password_hash.clone()).await? {
            return Err(AuthError::InvalidCredentials);
        }
        validate_password(&request.new_password)?;
        if verify_password(request.new_password.clone(), user.password_hash.clone()).await? {
            return Err(AuthError::Validation(
                "The new password must differ from the current password.",
            ));
        }
        let password_hash = hash_password(request.new_password).await?;
        let mut transaction = self
            .database
            .pool()
            .begin()
            .await
            .map_err(AuthError::internal)?;
        let updated = query_as::<_, UserRecord>(
            r"UPDATE users
               SET password_hash = $2, token_version = token_version + 1,
                   failed_login_attempts = 0, locked_until = NULL, updated_at = now()
               WHERE id = $1 AND token_version = $3
               RETURNING id, email, email_verified_at, display_name, password_hash, status, mfa_required,
                         token_version, failed_login_attempts, locked_until",
        )
        .bind(user.id)
        .bind(password_hash)
        .bind(user.token_version)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(AuthError::internal)?
        .ok_or(AuthError::Unauthorized)?;
        query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(user.id)
            .execute(&mut *transaction)
            .await
            .map_err(AuthError::internal)?;
        let bundle = self
            .create_session(&mut transaction, &updated, context)
            .await?;
        insert_audit(
            &mut transaction,
            Some(user.id),
            Some(bundle.session_id),
            "auth.password_changed",
            "success",
            context,
        )
        .await?;
        transaction.commit().await.map_err(AuthError::internal)?;
        Ok(bundle)
    }

    /// Update the public display name of the account.
    pub(super) async fn update_profile(
        &self,
        access_token: &str,
        request: UpdateProfileRequest,
        context: RequestContext<'_>,
    ) -> Result<MeResponse, AuthError> {
        let claims = self.decode_access_token(access_token)?;
        let display_name = match validate_display_name(&request.display_name) {
            Ok(name) => name,
            Err(error) => {
                self.active_profile(&claims).await?;
                return Err(error);
            }
        };
        let (id, email, email_verified, display_name, mfa_required) =
            query_as::<_, (Uuid, String, bool, String, bool)>(UPDATE_PROFILE)
                .bind(claims.sid)
                .bind(claims.sub)
                .bind(claims.ver)
                .bind(display_name)
                .bind(Uuid::new_v4())
                .bind(context.ip_address)
                .bind(context.user_agent.map(|value| truncate(value, 512)))
                .fetch_optional(self.database.pool())
                .await
                .map_err(AuthError::internal)?
                .ok_or(AuthError::Unauthorized)?;
        Ok(MeResponse {
            user: PublicUser {
                id,
                email,
                email_verified,
                display_name,
                mfa_required,
            },
        })
    }

    /// Permanently delete the account after a password step-up check.
    pub(super) async fn delete_account(
        &self,
        access_token: &str,
        request: PasswordConfirmationRequest,
        context: RequestContext<'_>,
    ) -> Result<(), AuthError> {
        let (claims, user) = self.authenticated_user(access_token).await?;
        if !verify_password(request.password, user.password_hash.clone()).await? {
            return Err(AuthError::InvalidCredentials);
        }
        let mut transaction = self
            .database
            .pool()
            .begin()
            .await
            .map_err(AuthError::internal)?;
        insert_audit(
            &mut transaction,
            Some(user.id),
            Some(claims.sid),
            "auth.account_deleted",
            "success",
            context,
        )
        .await?;
        let deleted = query_scalar::<_, Uuid>("DELETE FROM users WHERE id = $1 RETURNING id")
            .bind(user.id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(AuthError::internal)?;
        if deleted.is_none() {
            return Err(AuthError::Unauthorized);
        }
        transaction.commit().await.map_err(AuthError::internal)?;
        Ok(())
    }
}
