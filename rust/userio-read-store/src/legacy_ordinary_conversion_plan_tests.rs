use super::*;

fn ddl(name: &str, body: &str) -> String {
    format!("CREATE TABLE {name} {body}")
}
fn meta<'a>(name: &'a str, create_sql: &'a str) -> OldTableMetadata<'a> {
    OldTableMetadata {
        name,
        create_sql,
        has_extra_dependencies: false,
    }
}

#[test]
fn historical_old_shapes_and_fixed_order_are_uncommittable() {
    let schemas = [
        ddl("conversations", CONVERSATIONS_INITIAL),
        ddl("messages", MESSAGES_INITIAL),
        ddl("drafts", DRAFTS_SHAPE),
        ddl("identities", IDENTITIES_SHAPE),
        ddl("reply_rules", REPLY_RULES_SHAPE),
    ];
    let catalogue = ORDER
        .iter()
        .zip(&schemas)
        .map(|(table, sql)| meta(table.names().0, sql))
        .collect::<Vec<_>>();
    let plan = plan_legacy_ordinary_conversion(&catalogue, true).unwrap();
    assert_eq!(
        &plan.steps[..5],
        &ORDER
            .iter()
            .copied()
            .map(LegacyStep::RenameToLegacy)
            .collect::<Vec<_>>()
    );
    assert_eq!(plan.steps[5], LegacyStep::StageCurrentDataBase);
    let LegacyStep::ProposeOwnerBoundCopy(copy) = plan.steps[6] else {
        panic!("copy plan")
    };
    assert_eq!(
        copy.select_columns,
        "id,conversation_key,route_id,source,sender,NULL,'approve',updated_at"
    );
    assert!(copy.requires_verified_owner_parameter);
    assert_eq!(
        plan.steps[7],
        LegacyStep::DropOnlyAfterLosslessProof(LegacyTable::Conversations)
    );
    let LegacyStep::ProposeOwnerBoundCopy(copy) = plan.steps[8] else {
        panic!("message plan")
    };
    assert_eq!(
        copy.select_columns,
        "source,message_id,conversation_id,sender,body,received_at,NULL"
    );
    assert!(plan
        .blockers
        .contains(&LegacyBlocker::CredentialBearingProviderAccountsExcluded));
    assert!(plan
        .blockers
        .contains(&LegacyBlocker::VerifiedWritableOwnerMissing));
}

#[test]
fn old_additive_and_renamed_shapes_keep_exact_mapping() {
    for (shape, expr) in [
        (
            CONVERSATIONS_IDENTITY_ADDITIVE,
            "id,conversation_key,route_id,source,sender,identity_id,'approve',updated_at",
        ),
        (CONVERSATIONS_BOTH_ADDITIVE, CONVERSATIONS_TARGET),
        (CONVERSATIONS_FRESH, CONVERSATIONS_TARGET),
        (CONVERSATIONS_FIXTURE, CONVERSATIONS_TARGET),
    ] {
        let sql = ddl("\"legacy_conversations\"", shape);
        let plan =
            plan_legacy_ordinary_conversion(&[meta("legacy_conversations", &sql)], false).unwrap();
        assert_eq!(plan.steps[0], LegacyStep::StageCurrentDataBase);
        let LegacyStep::ProposeOwnerBoundCopy(copy) = plan.steps[1] else {
            panic!("copy plan")
        };
        assert_eq!(copy.select_columns, expr);
    }
}

#[test]
fn unknown_current_mixed_and_dependent_shapes_fail_closed() {
    let old = ddl("conversations", CONVERSATIONS_FRESH);
    let renamed = ddl("legacy_conversations", CONVERSATIONS_FRESH);
    assert_eq!(
        plan_legacy_ordinary_conversion(
            &[
                meta("conversations", &old),
                meta("legacy_conversations", &renamed)
            ],
            false
        ),
        Err(LegacyPlanError::MixedOrDuplicateTable(
            LegacyTable::Conversations
        ))
    );
    let changed = old.replace("id TEXT PRIMARY KEY", "user_id TEXT,id TEXT PRIMARY KEY");
    assert_eq!(
        plan_legacy_ordinary_conversion(&[meta("conversations", &changed)], false),
        Err(LegacyPlanError::UnsupportedShape(
            LegacyTable::Conversations
        ))
    );
    let mut dependent = meta("conversations", &old);
    dependent.has_extra_dependencies = true;
    assert_eq!(
        plan_legacy_ordinary_conversion(&[dependent], false),
        Err(LegacyPlanError::ExtraDependencies(
            LegacyTable::Conversations
        ))
    );
    assert_eq!(
        plan_legacy_ordinary_conversion(&[], false),
        Err(LegacyPlanError::MissingLegacyConversation)
    );
}
