-- Only request counters and idempotency identifiers are retained locally.
CREATE TABLE ai_daily_budget (
    day date PRIMARY KEY,
    requests integer NOT NULL CHECK (requests >= 0)
);

CREATE TABLE ai_requests (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_id uuid NOT NULL,
    day date NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, request_id)
);

CREATE INDEX ai_requests_account_day_idx ON ai_requests (user_id, day);
CREATE INDEX ai_requests_retention_idx ON ai_requests (created_at);
