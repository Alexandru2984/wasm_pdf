CREATE TABLE rag_documents (
    object_id uuid PRIMARY KEY REFERENCES storage_objects(id) ON DELETE CASCADE,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    source_sha256 text NOT NULL CHECK (source_sha256 ~ '^[0-9a-f]{64}$'),
    page_count integer NOT NULL CHECK (page_count BETWEEN 1 AND 128),
    chunk_count integer NOT NULL CHECK (chunk_count BETWEEN 1 AND 512),
    text_bytes bigint NOT NULL CHECK (text_bytes BETWEEN 1 AND 262144),
    indexed_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX rag_documents_owner_idx ON rag_documents (owner_id);

CREATE TABLE rag_chunks (
    id uuid PRIMARY KEY,
    object_id uuid NOT NULL REFERENCES rag_documents(object_id) ON DELETE CASCADE,
    page_number integer NOT NULL CHECK (page_number BETWEEN 1 AND 128),
    chunk_number integer NOT NULL CHECK (chunk_number BETWEEN 1 AND 512),
    excerpt text NOT NULL CHECK (octet_length(excerpt) BETWEEN 1 AND 1800),
    search_vector tsvector NOT NULL,
    UNIQUE (object_id, page_number, chunk_number)
);

CREATE INDEX rag_chunks_search_idx ON rag_chunks USING gin (search_vector);

-- Text indexes are revoked in the same transaction that makes a PDF unavailable.
-- The storage worker can retry physical deletion without retaining searchable text.
CREATE FUNCTION revoke_rag_document() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM rag_documents WHERE object_id = NEW.id;
    RETURN NEW;
END;
$$;

CREATE TRIGGER storage_revoke_rag_document
AFTER UPDATE OF state, owner_id ON storage_objects
FOR EACH ROW
WHEN (OLD.state = 'ready' AND (NEW.state <> 'ready' OR NEW.owner_id IS DISTINCT FROM OLD.owner_id))
EXECUTE FUNCTION revoke_rag_document();
