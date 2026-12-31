use sqlx::{query, query_scalar};
use time::Date;
use uuid::Uuid;

use crate::Database;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reservation {
    Admitted,
    Duplicate,
    AccountLimit,
    GlobalLimit,
    Unauthorized,
}

#[derive(Clone)]
pub(super) struct Budget {
    database: Database,
    pub account_limit: i64,
    global_limit: i64,
}

impl Budget {
    pub(super) const fn new(database: Database, account_limit: i64, global_limit: i64) -> Self {
        Self {
            database,
            account_limit,
            global_limit,
        }
    }

    pub(super) async fn remaining(&self, user: Uuid) -> Result<i64, sqlx::Error> {
        let count: i64 = query_scalar("SELECT count(*) FROM ai_requests WHERE user_id = $1 AND day = (now() AT TIME ZONE 'UTC')::date")
            .bind(user).fetch_one(self.database.pool()).await?;
        Ok((self.account_limit - count).max(0))
    }

    /// Reserve an attempt before any external call. The UTC-day row serializes
    /// concurrent reservations across all backend instances. Failed or cancelled
    /// upstream calls still consume their reservation because they may be billed.
    pub(super) async fn reserve(
        &self,
        user: Uuid,
        request_id: Uuid,
    ) -> Result<Reservation, sqlx::Error> {
        let mut tx = self.database.pool().begin().await?;
        let active: Option<Uuid> = query_scalar("SELECT id FROM users WHERE id = $1 AND status = 'active' AND email_verified_at IS NOT NULL FOR KEY SHARE")
            .bind(user).fetch_optional(&mut *tx).await?;
        if active.is_none() {
            return Ok(Reservation::Unauthorized);
        }
        let day: Date = query_scalar("SELECT (now() AT TIME ZONE 'UTC')::date")
            .fetch_one(&mut *tx)
            .await?;
        query("INSERT INTO ai_daily_budget (day, requests) VALUES ($1, 0) ON CONFLICT DO NOTHING")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        let global: i32 =
            query_scalar("SELECT requests FROM ai_daily_budget WHERE day = $1 FOR UPDATE")
                .bind(day)
                .fetch_one(&mut *tx)
                .await?;
        let duplicate: bool = query_scalar(
            "SELECT EXISTS (SELECT 1 FROM ai_requests WHERE user_id = $1 AND request_id = $2)",
        )
        .bind(user)
        .bind(request_id)
        .fetch_one(&mut *tx)
        .await?;
        if duplicate {
            return Ok(Reservation::Duplicate);
        }
        let account: i64 =
            query_scalar("SELECT count(*) FROM ai_requests WHERE user_id = $1 AND day = $2")
                .bind(user)
                .bind(day)
                .fetch_one(&mut *tx)
                .await?;
        if account >= self.account_limit {
            return Ok(Reservation::AccountLimit);
        }
        if i64::from(global) >= self.global_limit {
            return Ok(Reservation::GlobalLimit);
        }
        let inserted = query("INSERT INTO ai_requests (user_id, request_id, day) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(user).bind(request_id).bind(day).execute(&mut *tx).await?;
        if inserted.rows_affected() != 1 {
            return Ok(Reservation::Duplicate);
        }
        query("UPDATE ai_daily_budget SET requests = requests + 1 WHERE day = $1")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Reservation::Admitted)
    }
}
