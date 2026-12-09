-- Price connections: Claude Code's managed settings, read with an Anthropic
-- Admin API key, whose modelPricing becomes imported price rows of one
-- contract (ADR 0031). Docs: Account > Price table, "From Claude Code's
-- managed settings".

CREATE TABLE price_connections (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    source text NOT NULL CHECK (source IN ('claude_code_managed_settings')),
    -- The key, sealed; never sent back.
    sealed_key text NOT NULL,
    key_hint text NOT NULL,
    -- The contract the imported rows belong to.
    contract text NOT NULL,
    -- The attribute name whose values say who is in which group.
    attribute_name text NOT NULL,
    created_by uuid REFERENCES people (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    import_requested_at timestamptz,
    last_import_started_at timestamptz,
    -- When the last import succeeded.
    last_import_at timestamptz,
    -- Why the last import failed; NULL once one succeeds.
    last_error text,
    -- The mode Anthropic reported at the last import: organization or
    -- rbac_groups.
    mode text,
    -- Rows the import left alone because a hand-entered row applies:
    -- [{"group", "model", "kind", "price"}].
    clashes jsonb NOT NULL DEFAULT '[]',
    UNIQUE (organization_id, source),
    UNIQUE (organization_id, id)
);

-- Each RBAC group of the connection, and the catch-all under the id
-- 'default', with its modelPricing only and the attribute value mapped to it.
CREATE TABLE price_connection_groups (
    organization_id uuid NOT NULL,
    connection_id uuid NOT NULL,
    group_id text NOT NULL,
    -- The group's place in Anthropic's order; the catch-all comes last.
    position integer NOT NULL,
    -- active, deleted or unknown.
    status text NOT NULL,
    -- The group's modelPricing, or NULL when it sets none.
    model_pricing jsonb,
    settings_updated_at timestamptz,
    -- The attribute value whose people get the group's rates; NULL until an
    -- org manager picks one. The catch-all needs none.
    attribute_key text,
    PRIMARY KEY (connection_id, group_id),
    FOREIGN KEY (organization_id, connection_id)
        REFERENCES price_connections (organization_id, id) ON DELETE CASCADE
);

-- One group per attribute value: Claude Code gives a member one group's
-- settings, so one value cannot stand for two groups.
CREATE UNIQUE INDEX price_connection_groups_one_per_value
    ON price_connection_groups (connection_id, attribute_key)
    WHERE attribute_key IS NOT NULL;
