//! Internal account metadata effect for an already admitted owner.
//! Missing account evidence refuses the entire projection. Binding-dependent
//! display metadata is observed from the exact owned row, never inferred from
//! a caller or used to grant admission or dispatch a provider operation.

use crate::{
    conversations::ConversationListRow,
    owner_read_router::{
        owner_accounts_projection::{
            AccountProjectionError, PublicAccountMetadata, PublicAccountRow,
        },
        ConversationListEffects, ListEffectError, ListRowEnrichment,
    },
    AdmittedOwner, ReadStore,
};

pub(crate) struct PublicAccountReadEffects<'a, E> {
    pub(crate) store: &'a ReadStore,
    pub(crate) conversations: &'a E,
}

impl<E: ConversationListEffects> ConversationListEffects for PublicAccountReadEffects<'_, E> {
    fn complete_accounts(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[PublicAccountRow],
    ) -> Result<Vec<PublicAccountMetadata>, AccountProjectionError> {
        rows.iter()
            .map(|row| {
                self.store
                    .public_metadata_for_account(owner, row)
                    .map_err(|_| AccountProjectionError)
            })
            .collect()
    }

    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        self.conversations.complete_list(owner, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner_read_router::{
        owner_accounts_projection::{account_projection, AccountRouteAdmission},
        OwnerGetReply,
    };
    use rusqlite::Connection;
    use serde_json::json;

    struct ConversationEffect;
    impl ConversationListEffects for ConversationEffect {
        fn complete_list(
            &self,
            _: &AdmittedOwner<'_>,
            _: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            panic!("account projection must not invoke conversation effects")
        }
    }

    fn fixture(dependent: bool) -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE provider_accounts(
                user_id TEXT NOT NULL,id TEXT NOT NULL,provider TEXT NOT NULL,
                display_name TEXT NOT NULL,can_read INTEGER NOT NULL,
                can_reply INTEGER NOT NULL,enabled INTEGER NOT NULL,
                PRIMARY KEY(user_id,id));
             CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT);
             CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,received_at REAL);
             INSERT INTO provider_accounts VALUES
                ('owner-a','phone:sip:fixture','phone','Fixture phone',1,0,1),
                ('owner-b','phone:sip:fixture','phone','Foreign phone',1,1,1),
                ('owner-b','zz-foreign','gmail','Foreign dependent',1,1,1);
             INSERT INTO conversations VALUES
                ('owner-a','same','phone:sip:fixture'),
                ('owner-b','same','phone:sip:fixture');
             INSERT INTO messages VALUES
                ('owner-a','same','phone',12.5),
                ('owner-b','same','phone',999);",
            )
            .unwrap();
        if dependent {
            connection
                .execute_batch(
                    "INSERT INTO provider_accounts VALUES
                    ('owner-a','zz-dependent','gmail','Dependent account',1,1,1);",
                )
                .unwrap();
        }
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        ReadStore { connection }
    }

    fn projection(store: &ReadStore, owner: &AdmittedOwner<'_>) -> OwnerGetReply {
        let effects = PublicAccountReadEffects {
            store,
            conversations: &ConversationEffect,
        };
        account_projection(
            store,
            AccountRouteAdmission {
                owner,
                read: true,
                send: true,
                download: true,
                read_only: false,
            },
            |owner, rows| effects.complete_accounts(owner, rows),
        )
    }

    fn unavailable() -> OwnerGetReply {
        OwnerGetReply::Handled {
            status: 500,
            body: json!({"error":"account list unavailable"}),
        }
    }

    #[test]
    fn actual_account_projection_uses_scoped_sqlite_metadata_effect() {
        let store = fixture(false);
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let OwnerGetReply::Handled { status, body } = projection(&store, &owner) else {
            panic!("account projection must handle request")
        };
        assert_eq!(status, 200);
        let rows = body["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "phone:sip:fixture");
        assert_eq!(rows[0]["display_name"], "Fixture phone");
        assert_eq!(rows[0]["last_message_at"], 12.5);
        assert_eq!(rows[0]["can_disconnect"], true);
        assert_eq!(rows[0]["source"], "phone");
        assert!(rows[0].get("transport").is_none());
    }

    #[test]
    fn one_dependent_account_refuses_entire_result_including_known_row() {
        let store = fixture(true);
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert_eq!(projection(&store, &owner), unavailable());
    }

    #[test]
    fn missing_or_foreign_mismatched_metadata_is_not_completed() {
        let store = fixture(false);
        let effects = PublicAccountReadEffects {
            store: &store,
            conversations: &ConversationEffect,
        };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let row = PublicAccountRow {
            id: "phone:sip:fixture".into(),
            provider: "phone".into(),
            display_name: "Foreign phone".into(),
            can_read: true,
            can_reply: true,
            enabled: true,
        };
        assert!(effects.complete_accounts(&owner, &[row]).is_err());
        let absent = AdmittedOwner::from_admission("absent-owner").unwrap();
        assert!(effects
            .complete_accounts(
                &absent,
                &[PublicAccountRow {
                    id: "phone:sip:fixture".into(),
                    provider: "phone".into(),
                    display_name: "Fixture phone".into(),
                    can_read: true,
                    can_reply: false,
                    enabled: true,
                }]
            )
            .is_err());
    }
}
