CREATE TABLE storage_binding (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    location text NOT NULL
);

CREATE TABLE storage_preferences (
    user_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    enabled boolean NOT NULL DEFAULT false
);

CREATE TABLE storage_objects (
    id uuid PRIMARY KEY,
    owner_id uuid REFERENCES users(id) ON DELETE SET NULL,
    filename text NOT NULL,
    size_bytes bigint NOT NULL CHECK (size_bytes BETWEEN 1 AND 33554432),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    state text NOT NULL CHECK (state IN ('uploading', 'ready', 'deleting')),
    upload_id text,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    cleanup_after timestamptz NOT NULL,
    CHECK (expires_at > created_at)
);

CREATE INDEX storage_objects_owner_idx ON storage_objects (owner_id, created_at DESC);
CREATE INDEX storage_objects_cleanup_idx ON storage_objects (cleanup_after, expires_at);
