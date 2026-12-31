ALTER TABLE storage_objects ADD COLUMN ready_at timestamptz;
UPDATE storage_objects SET ready_at = created_at WHERE state = 'ready';

CREATE TABLE webhook_key_binding (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32)
);

CREATE TABLE webhook_subscriptions (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL UNIQUE REFERENCES users(id) ON DELETE CASCADE,
    target_url text NOT NULL CHECK (octet_length(target_url) <= 2048),
    creation_key uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE webhook_deliveries (
    id uuid PRIMARY KEY,
    subscription_id uuid NOT NULL REFERENCES webhook_subscriptions(id) ON DELETE CASCADE,
    event_type text NOT NULL CHECK (event_type IN ('pdf.saved', 'pdf.deleted', 'webhook.test')),
    object_id uuid,
    request_key uuid,
    payload text NOT NULL CHECK (octet_length(payload) <= 2048),
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'processing', 'sent', 'dead')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 6),
    available_at timestamptz NOT NULL DEFAULT now(),
    claim_id uuid,
    lease_until timestamptz,
    last_status integer CHECK (last_status BETWEEN 100 AND 599),
    last_error text CHECK (last_error IN ('destination', 'dns', 'transport', 'http', 'expired', 'account')),
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    UNIQUE (subscription_id, event_type, object_id),
    UNIQUE (subscription_id, request_key),
    CHECK ((event_type = 'webhook.test' AND object_id IS NULL AND request_key IS NOT NULL)
        OR (event_type IN ('pdf.saved', 'pdf.deleted') AND object_id IS NOT NULL AND request_key IS NULL)),
    CHECK ((status = 'processing') = (claim_id IS NOT NULL AND lease_until IS NOT NULL)),
    CHECK ((status IN ('sent', 'dead')) = (finished_at IS NOT NULL))
);

CREATE INDEX webhook_deliveries_queue_idx ON webhook_deliveries (available_at, created_at)
    WHERE status = 'queued';
CREATE INDEX webhook_deliveries_lease_idx ON webhook_deliveries (lease_until)
    WHERE status = 'processing';
CREATE INDEX webhook_deliveries_subscription_idx ON webhook_deliveries (subscription_id, created_at DESC);
CREATE INDEX webhook_deliveries_retention_idx ON webhook_deliveries (created_at);
