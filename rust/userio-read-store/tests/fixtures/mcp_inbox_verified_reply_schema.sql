-- Exact existing legacy CREATE statements only; synthetic runtime fixture.
CREATE TABLE IF NOT EXISTS drafts (
                user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
                approved_at REAL,outbox_receipt TEXT,browser_notified_at REAL,
                sending_at REAL,delivery_state TEXT NOT NULL DEFAULT '',
                delivery_attempt_generation INTEGER NOT NULL DEFAULT 0,
                delivery_attempts INTEGER NOT NULL DEFAULT 0,
                delivery_next_check_at REAL,delivery_last_checked_at REAL,
                delivery_reason TEXT NOT NULL DEFAULT '',
                delivery_evidence_json TEXT NOT NULL DEFAULT '{}',
                PRIMARY KEY(user_id,id)
            );
CREATE TABLE IF NOT EXISTS task_mandates (
                user_id TEXT NOT NULL,id TEXT NOT NULL,issuer_user_id TEXT NOT NULL,
                task_id TEXT NOT NULL,actor_id TEXT NOT NULL,account_ref TEXT NOT NULL,
                channel TEXT NOT NULL,recipient_ids_json TEXT NOT NULL,purpose TEXT NOT NULL,
                max_sends INTEGER NOT NULL,version INTEGER NOT NULL,
                policy_hash TEXT NOT NULL,created_at REAL NOT NULL,expires_at REAL NOT NULL,
                revoked_at REAL,PRIMARY KEY(user_id,id)
            );
CREATE INDEX IF NOT EXISTS task_mandates_active_idx
                ON task_mandates(user_id,revoked_at,expires_at);
CREATE TABLE IF NOT EXISTS task_mandate_operations (
                user_id TEXT NOT NULL,mandate_id TEXT NOT NULL,operation_id TEXT NOT NULL,
                mandate_version INTEGER NOT NULL,operation_hash TEXT NOT NULL,
                operation_json TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,mandate_id) REFERENCES task_mandates(user_id,id)
            );
CREATE INDEX IF NOT EXISTS task_mandate_operations_count_idx
                ON task_mandate_operations(user_id,mandate_id);
CREATE TABLE IF NOT EXISTS task_contact_identity_bindings (
                user_id TEXT NOT NULL,id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,project_id TEXT NOT NULL,
                catalog_namespace TEXT NOT NULL,catalog_record_id TEXT NOT NULL,
                catalog_contact_id TEXT NOT NULL,provider TEXT NOT NULL,
                account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,peer_kind TEXT NOT NULL,
                endpoint_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                identity_hash TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,id),
                UNIQUE(user_id,task_id,actor_id,catalog_namespace,catalog_record_id,
                       catalog_contact_id,account_ref,provider)
            );
CREATE TABLE IF NOT EXISTS task_contact_qualifications (
                user_id TEXT NOT NULL,id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,project_id TEXT NOT NULL,
                catalog_namespace TEXT NOT NULL,catalog_record_id TEXT NOT NULL,
                catalog_contact_id TEXT NOT NULL,catalog_revision TEXT NOT NULL,
                contact_version TEXT NOT NULL,provider TEXT NOT NULL,
                account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,peer_kind TEXT NOT NULL,
                endpoint_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                identity_binding_id TEXT NOT NULL,
                binding_hash TEXT NOT NULL,
                expires_at REAL NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,id),
                UNIQUE(user_id,task_id,actor_id,catalog_namespace,catalog_record_id,
                       catalog_contact_id,catalog_revision,account_ref,provider,peer_id),
                FOREIGN KEY(user_id,identity_binding_id)
                    REFERENCES task_contact_identity_bindings(user_id,id)
            );
CREATE INDEX IF NOT EXISTS task_contact_qualification_identity_idx
                ON task_contact_qualifications(user_id,account_ref,provider,peer_id);
CREATE TABLE IF NOT EXISTS task_mandate_qualifications (
                user_id TEXT NOT NULL,mandate_id TEXT NOT NULL,
                qualification_id TEXT NOT NULL,task_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,account_ref TEXT NOT NULL,provider TEXT NOT NULL,
                peer_id TEXT NOT NULL,binding_hash TEXT NOT NULL,
                PRIMARY KEY(user_id,mandate_id,qualification_id),
                UNIQUE(user_id,mandate_id,account_ref,provider,peer_id),
                FOREIGN KEY(user_id,mandate_id) REFERENCES task_mandates(user_id,id),
                FOREIGN KEY(user_id,qualification_id)
                    REFERENCES task_contact_qualifications(user_id,id)
            );
CREATE TABLE IF NOT EXISTS task_mandate_draft_claims (
                user_id TEXT NOT NULL,draft_id TEXT NOT NULL,mandate_id TEXT NOT NULL,
                operation_id TEXT NOT NULL,qualification_id TEXT NOT NULL,
                operation_hash TEXT NOT NULL,binding_hash TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,draft_id),
                UNIQUE(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,mandate_id,operation_id)
                    REFERENCES task_mandate_operations(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,qualification_id)
                    REFERENCES task_contact_qualifications(user_id,id)
            );
CREATE INDEX IF NOT EXISTS task_mandate_draft_claim_operation_idx
                ON task_mandate_draft_claims(user_id,mandate_id,operation_id);
