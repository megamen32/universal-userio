#!/usr/bin/env python3
"""Prepare and switch the existing UserIO installation to three containers.

Secrets stay in a root-only runtime configuration, outside Git and build input.
The original units and deployment files remain available for rollback.
"""
from __future__ import annotations

import argparse
import ast
import errno
import hashlib
import io
import json
import os
import pwd
from pathlib import Path, PurePosixPath
import re
import runpy
import shutil
import socket
import sqlite3
import stat
import subprocess
import sys
import tarfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
CONFIG = Path('/etc/userio-containers')
BACKUP = Path('/var/backups/universal-userio/containers-20261015')
VOICE_ARCHIVE_ROOT = Path('/var/backups/universal-userio')
VOICE_ARCHIVE_LOCK = Path('/run/lock/userio-voice-archive.lock')
ROLLBACK_BACKUP_ROOT = Path('/var/backups/universal-userio')
BACKEND_RELEASE_LOCK = Path('/run/lock/userio-backend-release.lock')
BACKEND_WHATSAPP_PORT = 18096
VOICE_PROC_ROOT = Path('/proc')
VOICE_CONTAINER = 'userio-voice'
VOICE_IMAGE_REPOSITORY = 'ghcr.io/megamen32/universal-userio-voice'
VOICE_ROLLBACK_PREFIX = 'userio-voice-prev-'
VOICE_CONFIG_FILES = ('compose.host.json', 'voice.json', 'processes.json')
VOICE_CONFIG_DESTINATION = '/etc/userio-containers'
VOICE_SECRETARY_CONFIGS = {
    '/etc/agentcall-secretary-voice.json',
    '/etc/agentcall-secretary-identities.json',
}
SECRET_FIELD = re.compile(r'(?:pass(?:word)?|secret|token|api[_-]?key|credential|authorization|private[_-]?key|access[_-]?key|client[_-]?secret|(?:^|[_-])key(?:$|[_-]))', re.I)
REMOTE = 'roomhacker@192.168.2.5'
ASTERISK_HOSTS = (
    ('roomhacker@192.168.2.75', 'roomhacker-server-88'),
    ('roomhacker@192.168.2.5', 'server-44'),
)
TELEMOST_ROOT = '/home/roomhacker/.local/state/userio-telemost'
WORKERS = {
    'universal-userio.service': ('core', ['python', '-m', 'universal_userio.runtime']),
    'userio-gmail-ingress.service': ('gmail', ['python', '-m', 'universal_userio.gmail_ingress']),
    'userio-max-ingress.service': ('max', ['python', '-m', 'universal_userio.max_ingress', '--backfill', '100']),
    'userio-sms-ingress.service': ('sms', ['python', '-m', 'universal_userio.sms_ingress']),
    'userio-agentcall-ingress.service': ('call-events', ['python', '-m', 'universal_userio.agentcall_ingress']),
    'userio-agentcall-archive-ingress.service': ('call-archive', ['python', '-m', 'universal_userio.agentcall_archive_ingress']),
    'userio-matrix-bridge.service': ('matrix-bridge', ['python', '/opt/userio-matrix-bridge/bridge.py', '--config', '/var/lib/userio-matrix-bridge/config.json']),
    'userio-hermes-dispatcher.service': ('secretary', ['python', '/opt/userio-migration-deps/userio_hermes_dispatcher.py']),
    'userio-telegram-ingress.service': ('telegram', ['/usr/local/bin/userio-telegram-grammers']),
    'userio-whatsapp-qr.service': ('whatsapp', ['node', '/opt/userio-whatsapp-qr/server.mjs']),
    'userio-sip-provision.service': ('sip-settings', ['python', '-m', 'universal_userio.sip_connections']),
}
VOICE = {
    'agentcall-gatewayd.service': ('gateway', ['python', '/usr/local/lib/agentcall/agentcall_realtime_bridge.py',
        '--host', '127.0.0.1', '--port', '9092', '--event-socket', '/run/agentcall/gatewayd.sock',
        '--control-socket', '/run/agentcall/control.sock']),
    'agentcall-secretary-api.service': ('voice-api', ['python', '/usr/local/lib/agentcall/agentcall_secretary_api.py']),
    'agentcall-tts-local.service': ('tts', ['/opt/tts/bin/python', '/usr/local/lib/agentcall/tts_local.py']),
    'agentcall-tts-shim.service': ('tts-fallback', ['python', '/usr/local/lib/agentcall/tts_shim.py']),
}
PLATFORM_DROPIN = Path('/etc/systemd/system/agentcall-gatewayd.service.d/userio-container-platform.conf')
NATIVE_CORE_PACKAGING_MARKER = 'deploy/containers/check_userio_core.py'
NATIVE_SERVER_PACKAGING_MARKER = 'deploy/containers/check_userio_native_server.py'
NATIVE_READ_STORE_MARKER = 'rust/userio-native-server/src/read_store_startup.rs'
SMS_NATIVE_PROVIDER_MARKER = 'rust/userio-native-server/src/sms_native_provider_selection.rs'
NATIVE_YANDEX_FACTORY_MARKER = 'rust/userio-read-store/src/configured_yandex_connected_source.rs'
NATIVE_MAX_FACTORY_MARKER = 'rust/userio-read-store/src/configured_max_poll_source.rs'
BACKEND_NATIVE_READ_STORE_HASH_PATHS = (
    'rust/userio-read-store/Cargo.lock',
    'rust/userio-read-store/Cargo.toml',
    'rust/userio-read-store/src/account_preference_base_schema.rs',
    'rust/userio-read-store/src/account_preference_base_schema_tests.rs',
    'rust/userio-read-store/src/accounts.rs',
    'rust/userio-read-store/src/anonymous_visitor_plan.rs',
    'rust/userio-read-store/src/anonymous_visitor_plan_tests.rs',
    'rust/userio-read-store/src/attachment_metadata_schema_migration.rs',
    'rust/userio-read-store/src/attachment_metadata_schema_migration_tests.rs',
    'rust/userio-read-store/src/auth_startup_config.rs',
    'rust/userio-read-store/src/auth_startup_config_tests.rs',
    'rust/userio-read-store/src/bearer_header_text.rs',
    'rust/userio-read-store/src/call_audio_projection.rs',
    'rust/userio-read-store/src/concrete_owner_read_service.rs',
    'rust/userio-read-store/src/configured_auth_match.rs',
    'rust/userio-read-store/src/configured_capability_observation_tests.rs',
    'rust/userio-read-store/src/configured_owner_principal.rs',
    'rust/userio-read-store/src/configured_owner_principal_tests.rs',
    'rust/userio-read-store/src/connection_principal_fixture.rs',
    'rust/userio-read-store/src/context_model_labels.rs',
    'rust/userio-read-store/src/context_order_wire.rs',
    'rust/userio-read-store/src/contact_draft_base_schema.rs',
    'rust/userio-read-store/src/contact_draft_base_schema_tests.rs',
    'rust/userio-read-store/src/contact_names_schema_migration.rs',
    'rust/userio-read-store/src/contact_names_schema_migration_tests.rs',
    'rust/userio-read-store/src/conversation_identity.rs',
    'rust/userio-read-store/src/conversation_schema_migration.rs',
    'rust/userio-read-store/src/conversation_schema_migration_tests.rs',
    'rust/userio-read-store/src/conversations.rs',
    'rust/userio-read-store/src/core_read_dependency_plan.rs',
    'rust/userio-read-store/src/core_read_schema.rs',
    'rust/userio-read-store/src/core_read_schema_tests.rs',
    'rust/userio-read-store/src/cursor_reads.rs',
    'rust/userio-read-store/src/draft_add_text.rs',
    'rust/userio-read-store/src/draft_add_text_alias.sql',
    'rust/userio-read-store/src/draft_add_text_insert.sql',
    'rust/userio-read-store/src/draft_approval_prerequisite.rs',
    'rust/userio-read-store/src/draft_approved_replay_fixture.rs',
    'rust/userio-read-store/src/draft_browser_mark.rs',
    'rust/userio-read-store/src/draft_browser_mark.sql',
    'rust/userio-read-store/src/draft_browser_notified.sql',
    'rust/userio-read-store/src/draft_context_bind.rs',
    'rust/userio-read-store/src/draft_context_bind_insert.sql',
    'rust/userio-read-store/src/draft_context_bind_select.sql',
    'rust/userio-read-store/src/draft_context_float_tests.rs',
    'rust/userio-read-store/src/draft_delete_contract.rs',
    'rust/userio-read-store/src/draft_delete_contract_tests.rs',
    'rust/userio-read-store/src/draft_delete_store.rs',
    'rust/userio-read-store/src/draft_delete_store_delete.sql',
    'rust/userio-read-store/src/draft_delete_store_select.sql',
    'rust/userio-read-store/src/draft_delivery_history_fixture.rs',
    'rust/userio-read-store/src/draft_edit_effect.rs',
    'rust/userio-read-store/src/draft_edit_effect_tests.rs',
    'rust/userio-read-store/src/draft_edit_patch.rs',
    'rust/userio-read-store/src/draft_edit_patch_tests.rs',
    'rust/userio-read-store/src/draft_edit_store.rs',
    'rust/userio-read-store/src/draft_edit_store_select.sql',
    'rust/userio-read-store/src/draft_edit_store_update.sql',
    'rust/userio-read-store/src/draft_expiry_effect.rs',
    'rust/userio-read-store/src/draft_notification_candidate.sql',
    'rust/userio-read-store/src/draft_notification_read.rs',
    'rust/userio-read-store/src/draft_prepare_contract.rs',
    'rust/userio-read-store/src/draft_prepare_storage_fixture.rs',
    'rust/userio-read-store/src/draft_prepare_store.rs',
    'rust/userio-read-store/src/draft_prepare_store_binding.sql',
    'rust/userio-read-store/src/draft_prepare_store_literal.rs',
    'rust/userio-read-store/src/draft_prepare_store_select.sql',
    'rust/userio-read-store/src/draft_prepare_store_tests.rs',
    'rust/userio-read-store/src/draft_rejection_select.sql',
    'rust/userio-read-store/src/draft_rejection_store.rs',
    'rust/userio-read-store/src/draft_rejection_update.sql',
    'rust/userio-read-store/src/draft_schema_migration.rs',
    'rust/userio-read-store/src/draft_schema_migration_tests.rs',
    'rust/userio-read-store/src/draft_status_fixture.rs',
    'rust/userio-read-store/src/email_imap_read.rs',
    'rust/userio-read-store/src/email_rfc822_decode.rs',
    'rust/userio-read-store/src/email_rfc822_decode_tests.rs',
    'rust/userio-read-store/src/himalaya_read_process.rs',
    'rust/userio-read-store/src/http_credential_dispatch.rs',
    'rust/userio-read-store/src/http_draft_approve_prerequisite.rs',
    'rust/userio-read-store/src/lib.rs',
    'rust/userio-read-store/src/login_challenge_plan.rs',
    'rust/userio-read-store/src/login_challenge_plan_tests.rs',
    'rust/userio-read-store/src/login_challenge_transaction_fixture_tests.rs',
    'rust/userio-read-store/src/login_identity_lookup.rs',
    'rust/userio-read-store/src/max_mcp_media_fixture.rs',
    'rust/userio-read-store/src/max_message_read_fixture.rs',
    'rust/userio-read-store/src/max_task_reply_fixture.rs',
    'rust/userio-read-store/src/mcp_channels_list.rs',
    'rust/userio-read-store/src/mcp_channels_list_tests.rs',
    'rust/userio-read-store/src/mcp_inbox_list.rs',
    'rust/userio-read-store/src/mcp_inbox_list_tests.rs',
    'rust/userio-read-store/src/mcp_inbox_max_association.rs',
    'rust/userio-read-store/src/mcp_inbox_nonmax_association.rs',
    'rust/userio-read-store/src/message_history.rs',
    'rust/userio-read-store/src/message_history_metadata_migration.rs',
    'rust/userio-read-store/src/message_history_metadata_migration_tests.rs',
    'rust/userio-read-store/src/message_read_schema_migration.rs',
    'rust/userio-read-store/src/message_read_schema_migration_tests.rs',
    'rust/userio-read-store/src/message_reads.rs',
    'rust/userio-read-store/src/oauth_client_read_fixture_tests.rs',
    'rust/userio-read-store/src/oauth_code_exchange_plan.rs',
    'rust/userio-read-store/src/oauth_code_exchange_plan_tests.rs',
    'rust/userio-read-store/src/oauth_code_read_fixture_tests.rs',
    'rust/userio-read-store/src/oauth_code_transaction_fixture_tests.rs',
    'rust/userio-read-store/src/oauth_consent_preflight.rs',
    'rust/userio-read-store/src/oauth_consent_preflight_tests.rs',
    'rust/userio-read-store/src/oauth_public_response.rs',
    'rust/userio-read-store/src/oauth_refresh_plan.rs',
    'rust/userio-read-store/src/oauth_refresh_plan_tests.rs',
    'rust/userio-read-store/src/oauth_refresh_same_store_fixture_tests.rs',
    'rust/userio-read-store/src/oauth_refresh_transaction_fixture_tests.rs',
    'rust/userio-read-store/src/ordinary_history_completion.rs',
    'rust/userio-read-store/src/ordinary_history_completion_tests.rs',
    'rust/userio-read-store/src/ordinary_history_draft_details.rs',
    'rust/userio-read-store/src/ordinary_history_effect_gate.rs',
    'rust/userio-read-store/src/ordinary_history_effect_gate_tests.rs',
    'rust/userio-read-store/src/ordinary_history_enrichment.rs',
    'rust/userio-read-store/src/ordinary_history_enrichment_tests.rs',
    'rust/userio-read-store/src/ordinary_stored_history.rs',
    'rust/userio-read-store/src/outer_refusal_envelope.rs',
    'rust/userio-read-store/src/owner_account_classifier.rs',
    'rust/userio-read-store/src/owner_account_public_facts.rs',
    'rust/userio-read-store/src/owner_account_read_effects.rs',
    'rust/userio-read-store/src/owner_accounts_projection.rs',
    'rust/userio-read-store/src/owner_ai_preference.rs',
    'rust/userio-read-store/src/owner_capability_preferences.rs',
    'rust/userio-read-store/src/ordinary_message_base_schema.rs',
    'rust/userio-read-store/src/ordinary_message_base_schema_tests.rs',
    'rust/userio-read-store/src/ordinary_schema_prefix.rs',
    'rust/userio-read-store/src/ordinary_schema_prefix_tests.rs',
    'rust/userio-read-store/src/owner_context_preference.rs',
    'rust/userio-read-store/src/owner_list_read_effects.rs',
    'rust/userio-read-store/src/owner_read_router.rs',
    'rust/userio-read-store/src/owner_read_router_tests.rs',
    'rust/userio-read-store/src/owner_read_service.rs',
    'rust/userio-read-store/src/owner_reading_preference.rs',
    'rust/userio-read-store/src/owner_send_preference.rs',
    'rust/userio-read-store/src/password_issuance_transaction_fixture.rs',
    'rust/userio-read-store/src/password_lookup.rs',
    'rust/userio-read-store/src/password_verification.rs',
    'rust/userio-read-store/src/pending_draft_get.rs',
    'rust/userio-read-store/src/pending_draft_get_tests.rs',
    'rust/userio-read-store/src/pending_draft_list.rs',
    'rust/userio-read-store/src/pending_draft_list_tests.rs',
    'rust/userio-read-store/src/phone_archive_claim_decoder.rs',
    'rust/userio-read-store/src/phone_archive_manifest.rs',
    'rust/userio-read-store/src/phone_archive_receipt.rs',
    'rust/userio-read-store/src/phone_archive_receipt_decoder.rs',
    'rust/userio-read-store/src/phone_audio_candidate.rs',
    'rust/userio-read-store/src/phone_history_admission.rs',
    'rust/userio-read-store/src/phone_history_handler.rs',
    'rust/userio-read-store/src/phone_history_legacy_policy.rs',
    'rust/userio-read-store/src/phone_history_response.rs',
    'rust/userio-read-store/src/poll_message_field.rs',
    'rust/userio-read-store/src/poll_message_metadata_fixture.rs',
    'rust/userio-read-store/src/poll_message_snapshot_fixture.rs',
    'rust/userio-read-store/src/poll_observation_base_schema.rs',
    'rust/userio-read-store/src/poll_observation_base_schema_tests.rs',
    'rust/userio-read-store/src/poll_observation_effect.rs',
    'rust/userio-read-store/src/poll_observation_effect_tests.rs',
    'rust/userio-read-store/src/poll_task_association_fixture.rs',
    'rust/userio-read-store/src/principal_resolution.rs',
    'rust/userio-read-store/src/principal_verified_stage_tests.rs',
    'rust/userio-read-store/src/private_context_route.rs',
    'rust/userio-read-store/src/private_context_route_tests.rs',
    'rust/userio-read-store/src/private_issuance_plan_contract.rs',
    'rust/userio-read-store/src/private_read_http.rs',
    'rust/userio-read-store/src/private_read_http_tests.rs',
    'rust/userio-read-store/src/private_read_raw_target_tests.rs',
    'rust/userio-read-store/src/private_read_response_parts.rs',
    'rust/userio-read-store/src/private_read_service.rs',
    'rust/userio-read-store/src/private_read_target.rs',
    'rust/userio-read-store/src/private_revocation_plan_contract.rs',
    'rust/userio-read-store/src/private_stored_token.rs',
    'rust/userio-read-store/src/private_stored_token_gate_tests.rs',
    'rust/userio-read-store/src/private_stored_token_tests.rs',
    'rust/userio-read-store/src/private_token_digest.rs',
    'rust/userio-read-store/src/profile_share_metadata.rs',
    'rust/userio-read-store/src/profile_share_metadata_tests.rs',
    'rust/userio-read-store/src/question_consent_binding.rs',
    'rust/userio-read-store/src/question_consent_binding_tests.rs',
    'rust/userio-read-store/src/read_contract.rs',
    'rust/userio-read-store/src/read_configured_metadata.rs',
    'rust/userio-read-store/src/read_configured_metadata_completion.rs',
    'rust/userio-read-store/src/read_configured_metadata_owner_dispatch.rs',
    'rust/userio-read-store/src/read_configured_metadata_tests.rs',
    'rust/userio-read-store/src/read_combined_runtime_custody.rs',
    'rust/userio-read-store/src/read_combined_runtime_custody_tests.rs',
    'rust/userio-read-store/src/read_combined_configured_dispatch.rs',
    'rust/userio-read-store/src/read_combined_configured_dispatch_tests.rs',
    'rust/userio-read-store/src/raw_http_head.rs',
    'rust/userio-read-store/src/raw_http_head_wire.rs',
    'rust/userio-read-store/src/raw_http_head_tests.rs',
    'rust/userio-read-store/src/native_raw_configured_transport.rs',
    'rust/userio-read-store/src/native_raw_configured_dispatch.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/channels.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/context.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/conversations.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/direct_rest.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/inbox.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/metadata.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/policy.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/primary_actions.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/primary_admission.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/search.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/secretary.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/workspace.rs',
    'rust/userio-read-store/src/read_combined_startup_selection.rs',
    'rust/userio-read-store/src/read_combined_startup_selection_tests.rs',
    'rust/userio-read-store/src/read_process_startup.rs',
    'rust/userio-read-store/src/read_runtime_analysis_policy_tests.rs',
    'rust/userio-read-store/src/read_runtime_reading_preference_tests.rs',
    'rust/userio-read-store/src/read_startup_config.rs',
    'rust/userio-read-store/src/read_startup_dependencies.rs',
    'rust/userio-read-store/src/read_state_effect.rs',
    'rust/userio-read-store/src/draft_context_base_schema.rs',
    'rust/userio-read-store/src/draft_context_base_schema_tests.rs',
    'rust/userio-read-store/src/reconciliation_events_base_schema.rs',
    'rust/userio-read-store/src/reconciliation_events_base_schema_tests.rs',
    'rust/userio-read-store/src/read_trusted_startup_composition.rs',
    'rust/userio-read-store/src/read_trusted_startup_composition_tests.rs',
    'rust/userio-read-store/src/registered_matrix_account.rs',
    'rust/userio-read-store/src/registered_matrix_account_tests.rs',
    'rust/userio-read-store/src/request_credential_selection.rs',
    'rust/userio-read-store/src/runtime_identity.rs',
    'rust/userio-read-store/src/runtime_identity_file.rs',
    'rust/userio-read-store/src/search_attachment_exact.rs',
    'rust/userio-read-store/src/search_attachment_exact.sql',
    'rust/userio-read-store/src/search_attachment_exact_tests.rs',
    'rust/userio-read-store/src/search_attachment_recheck_page.sql',
    'rust/userio-read-store/src/search_combined_attachment_fixture.rs',
    'rust/userio-read-store/src/search_combined_exact.sql',
    'rust/userio-read-store/src/search_combined_final.rs',
    'rust/userio-read-store/src/search_combined_final_tests.rs',
    'rust/userio-read-store/src/search_combined_mcp_request.rs',
    'rust/userio-read-store/src/search_combined_mcp_request_tests.rs',
    'rust/userio-read-store/src/search_coverage_projection.rs',
    'rust/userio-read-store/src/search_exact_bench.rs',
    'rust/userio-read-store/src/search_exact_composition.rs',
    'rust/userio-read-store/src/search_exact_page.rs',
    'rust/userio-read-store/src/search_exact_revalidation.rs',
    'rust/userio-read-store/src/search_exact_union_contract.rs',
    'rust/userio-read-store/src/search_final_rows.rs',
    'rust/userio-read-store/src/search_fuzzy_deadline.rs',
    'rust/userio-read-store/src/search_fuzzy_page.rs',
    'rust/userio-read-store/src/search_fuzzy_revalidation.rs',
    'rust/userio-read-store/src/search_private_entry.rs',
    'rust/userio-read-store/src/search_private_http_envelope_tests.rs',
    'rust/userio-read-store/src/search_relational_base_schema.rs',
    'rust/userio-read-store/src/search_relational_base_schema_tests.rs',
    'rust/userio-read-store/src/search_document_base_schema.rs',
    'rust/userio-read-store/src/search_document_base_schema_tests.rs',
    'rust/userio-read-store/src/search_text_udf.rs',
    'rust/userio-read-store/src/search_text_udf_tests.rs',
    'rust/userio-read-store/src/attachment_cleanup_revision_structure.rs',
    'rust/userio-read-store/src/attachment_cleanup_revision_structure_tests.rs',
    'rust/userio-read-store/src/attachment_fts_base_schema.rs',
    'rust/userio-read-store/src/attachment_fts_base_schema_tests.rs',
    'rust/userio-read-store/src/contact_search_triggers.rs',
    'rust/userio-read-store/src/contact_search_triggers_tests.rs',
    'rust/userio-read-store/src/search_message_triggers.rs',
    'rust/userio-read-store/src/search_message_triggers_tests.rs',
    'rust/userio-read-store/src/search_structure_prefix.rs',
    'rust/userio-read-store/src/search_structure_prefix_tests.rs',
    'rust/userio-read-store/src/phone_alias_base_schema.rs',
    'rust/userio-read-store/src/phone_alias_base_schema_tests.rs',
    'rust/userio-read-store/src/search_backfill_private_plan.rs',
    'rust/userio-read-store/src/search_backfill_private_plan_tests.rs',
    'rust/userio-read-store/src/writer_connection_policy.rs',
    'rust/userio-read-store/src/writer_startup_descriptor.rs',
    'rust/userio-read-store/src/writer_startup_descriptor_tests.rs',
    'rust/userio-read-store/src/writer_connection_policy_tests.rs',
    'rust/userio-read-store/src/wal_checkpoint_policy.rs',
    'rust/userio-read-store/src/wal_checkpoint_policy_tests.rs',
    'rust/userio-read-store/src/workspace_policy_base_schema.rs',
    'rust/userio-read-store/src/workspace_policy_base_schema_tests.rs',
    'rust/userio-read-store/src/search_catalog_observation.rs',
    'rust/userio-read-store/src/search_catalog_observation_tests.rs',
    'rust/userio-read-store/src/ordinary_base_order_observation.rs',
    'rust/userio-read-store/src/ordinary_rollback_snapshot_scope.rs',
    'rust/userio-read-store/src/ordinary_base_order_observation_tests.rs',
    'rust/userio-read-store/src/message_outbox_receipt_schema.rs',
    'rust/userio-read-store/src/message_outbox_receipt_schema_tests.rs',
    'rust/userio-read-store/src/conversation_summary_base_schema.rs',
    'rust/userio-read-store/src/conversation_summary_base_schema_tests.rs',
    'rust/userio-read-store/src/summary_retention_private_plan.rs',
    'rust/userio-read-store/src/summary_retention_private_plan_tests.rs',
    'rust/userio-read-store/src/search_normalization_custody.rs',
    'rust/userio-read-store/src/search_normalization_custody_tests.rs',
    'rust/userio-read-store/src/search_request_params.rs',
    'rust/userio-read-store/src/semantic_provider_embedding_post_tests.rs',
    'rust/userio-read-store/src/semantic_provider_failure_fallback.rs',
    'rust/userio-read-store/src/stored_self_display.rs',
    'rust/userio-read-store/src/stored_self_display_tests.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_proposal.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_update.sql',
    'rust/userio-read-store/src/webhook_status_read.rs',
    'rust/userio-read-store/src/webhook_status_read.sql',
    'rust/userio-read-store/src/webhook_status_read_tests.rs',
    'rust/userio-read-store/src/semantic_configured_fallback.rs',
    'rust/userio-read-store/src/workspace_exclusion_add_ignore_rule.sql',
    'rust/userio-read-store/src/workspace_exclusion_add_upsert.sql',
    'rust/userio-read-store/src/workspace_exclusion_remove_ignore_rule.sql',
    'rust/userio-read-store/src/workspace_exclusion_setting_proposal.rs',
    'rust/userio-read-store/src/semantic_unconfigured_response.rs',
    'rust/userio-read-store/src/workspace_chat_setting_delete_exclusion.sql',
    'rust/userio-read-store/src/workspace_chat_setting_delete_rule.sql',
    'rust/userio-read-store/src/workspace_chat_setting_proposal.rs',
    'rust/userio-read-store/src/workspace_chat_setting_retire.sql',
    'rust/userio-read-store/src/workspace_chat_setting_upsert_exclusion.sql',
    'rust/userio-read-store/src/workspace_chat_setting_upsert_rule.sql',
    'rust/userio-read-store/src/workspace_default_bump.sql',
    'rust/userio-read-store/src/workspace_default_retire.sql',
    'rust/userio-read-store/src/workspace_default_retire_bot.sql',
    'rust/userio-read-store/src/workspace_default_setting_proposal.rs',
    'rust/userio-read-store/src/workspace_default_upsert.sql',
    'rust/userio-read-store/src/workspace_triage_setting_proposal.rs',
    'rust/userio-read-store/src/workspace_triage_setting_proposal.sql',
    'rust/userio-read-store/src/configured_connected_poll_source.rs',
    'rust/userio-read-store/src/configured_connected_poll_source_tests.rs',
    'rust/userio-read-store/src/semantic_private_envelope.rs',
    'rust/userio-read-store/src/semantic_private_envelope_tests.rs',
    'rust/userio-read-store/src/semantic_result_rank_plan_tests.rs',
    'rust/userio-read-store/src/coverage_ttl.rs',
    'rust/userio-read-store/src/coverage_ttl_tests.rs',
    'rust/userio-read-store/src/semantic_response_coverage_cache.rs',
    'rust/userio-read-store/src/semantic_response_coverage_cache_tests.rs',
    'rust/userio-read-store/src/context_window_limits_read.sql',
    'rust/userio-read-store/src/workspace_claim_log_attempt_read.sql',
    'rust/userio-read-store/src/workspace_claim_log_claim_read.sql',
    'rust/userio-read-store/src/workspace_claim_log_read.rs',
    'rust/userio-read-store/src/workspace_claim_log_read_tests.rs',
    'rust/userio-read-store/src/workspace_policy_evaluate_mcp.rs',
    'rust/userio-read-store/src/workspace_policy_evaluate_mcp_tests.rs',
    'rust/userio-read-store/src/semantic_coverage_observation.rs',
    'rust/userio-read-store/src/semantic_coverage_observation_tests.rs',
    'rust/userio-read-store/src/workspace_exclusions_read.rs',
    'rust/userio-read-store/src/workspace_exclusions_read.sql',
    'rust/userio-read-store/src/workspace_exclusions_read_tests.rs',
    'rust/userio-read-store/src/configured_matrix_poll_ingress.rs',
    'rust/userio-read-store/src/search_exact_composition_tests.rs',
    'rust/userio-read-store/src/workspace_policy_chat_list.rs',
    'rust/userio-read-store/src/workspace_policy_chat_list.sql',
    'rust/userio-read-store/src/workspace_policy_chat_list_tests.rs',
    'rust/userio-read-store/src/workspace_policy_defaults_read.rs',
    'rust/userio-read-store/src/workspace_policy_defaults_read.sql',
    'rust/userio-read-store/src/workspace_policy_defaults_read_tests.rs',
    'rust/userio-read-store/src/workspace_triage_settings_read.rs',
    'rust/userio-read-store/src/workspace_triage_settings_read.sql',
    'rust/userio-read-store/src/workspace_triage_settings_read_tests.rs',
    'rust/userio-read-store/src/configured_matrix_poll_page.rs',
    'rust/userio-read-store/src/semantic_live_row_observation.rs',
    'rust/userio-read-store/src/semantic_live_row_observation_tests.rs',
    'rust/userio-read-store/src/secretary_latest_job_status.sql',
    'rust/userio-read-store/src/secretary_latest_triage_status.sql',
    'rust/userio-read-store/src/configured_telegram_registry_http.rs',
    'rust/userio-read-store/src/secretary_conversation_metadata.sql',
    'rust/userio-read-store/src/secretary_latest_event_metadata.rs',
    'rust/userio-read-store/src/secretary_latest_event_metadata.sql',
    'rust/userio-read-store/src/secretary_latest_event_metadata_tests.rs',
    'rust/userio-read-store/src/hybrid_exact_selection.rs',
    'rust/userio-read-store/src/bounded_context_descriptor_producer.rs',
    'rust/userio-read-store/src/bounded_context_descriptor_producer_tests.rs',
    'rust/userio-read-store/src/configured_telegram_registry_token.rs',
    'rust/userio-read-store/src/configured_telegram_registry_token_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_backup.rs',
    'rust/userio-read-store/src/private_path_writer_wal_backup_tests.rs',
    'rust/userio-read-store/src/python_float_wire.rs',
    'rust/userio-read-store/src/semantic_result_rank_plan.rs',
    'rust/userio-read-store/src/summary_work_arrival_frontier.rs',
    'rust/userio-read-store/src/summary_work_arrival_frontier_tests.rs',
    'rust/userio-read-store/src/bounded_context_final_budget.rs',
    'rust/userio-read-store/src/bounded_context_final_budget_tests.rs',
    'rust/userio-read-store/src/bounded_context_metadata_wire.rs',
    'rust/userio-read-store/src/bounded_context_metadata_wire_tests.rs',
    'rust/userio-read-store/src/configured_telegram_account_read.rs',
    'rust/userio-read-store/src/configured_telegram_account_read_tests.rs',
    'rust/userio-read-store/src/configured_telegram_registry_entry.rs',
    'rust/userio-read-store/src/configured_telegram_registry_entry_tests.rs',
    'rust/userio-read-store/src/private_path_writer_busy_policy.rs',
    'rust/userio-read-store/src/private_path_writer_busy_policy_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_runtime.rs',
    'rust/userio-read-store/src/private_path_writer_wal_runtime_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_transition.rs',
    'rust/userio-read-store/src/private_path_writer_wal_transition_tests.rs',
    'rust/userio-read-store/src/semantic_provider_qdrant_keyed_candidate.rs',
    'rust/userio-read-store/src/configured_matrix_vault_source_tests.rs',
    'rust/userio-read-store/src/configured_matrix_vault_source.rs',
    'rust/userio-read-store/src/configured_matrix_endpoint_binding.rs',
    'rust/userio-read-store/src/configured_matrix_poll_source_tests.rs',
    'rust/userio-read-store/src/configured_matrix_poll_source.rs',
    'rust/userio-read-store/src/bounded_context_metadata_window.rs',
    'rust/userio-read-store/src/bounded_context_metadata_window_tests.rs',
    'rust/userio-read-store/src/message_metadata_ambiguity_read.rs',
    'rust/userio-read-store/src/message_metadata_ambiguity_read_tests.rs',
    'rust/userio-read-store/src/owner_messages_after_metadata.rs',
    'rust/userio-read-store/src/owner_messages_after_metadata_tests.rs',
    'rust/userio-read-store/src/private_path_writer.rs',
    'rust/userio-read-store/src/private_path_writer_owner.rs',
    'rust/userio-read-store/src/private_path_writer_owner_tests.rs',
    'rust/userio-read-store/src/private_path_writer_tests.rs',
    'rust/userio-read-store/src/semantic_provider_qdrant_post.rs',
    'rust/userio-read-store/src/latest_incoming_message_metadata.rs',
    'rust/userio-read-store/src/latest_incoming_message_metadata_tests.rs',
    'rust/userio-read-store/src/local_mark_seen_candidate.rs',
    'rust/userio-read-store/src/local_mark_seen_candidate_tests.rs',
    'rust/userio-read-store/src/semantic_provider_embedding_post.rs',
    'rust/userio-read-store/src/local_read_through_candidate.rs',
    'rust/userio-read-store/src/local_read_through_candidate_tests.rs',
    'rust/userio-read-store/src/search_startup_backfill_compose.rs',
    'rust/userio-read-store/src/search_startup_backfill_compose_tests.rs',
    'rust/userio-read-store/src/summary_invalidation_candidates.rs',
    'rust/userio-read-store/src/summary_invalidation_candidates_tests.rs',
    'rust/userio-read-store/src/configured_gmail_protected_source.rs',
    'rust/userio-read-store/src/conversation_refresh_proposal.rs',
    'rust/userio-read-store/src/conversation_refresh_proposal_tests.rs',
    'rust/userio-read-store/src/max_stale_attachment_delete_source.rs',
    'rust/userio-read-store/src/max_stale_attachment_delete_source_tests.rs',
    'rust/userio-read-store/src/search_existing_init_observation.rs',
    'rust/userio-read-store/src/search_existing_init_observation_tests.rs',
    'rust/userio-read-store/src/semantic_provider_embedding_request.rs',
    'rust/userio-read-store/src/configured_gmail_reader_spec.rs',
    'rust/userio-read-store/src/attachment_upsert_source.rs',
    'rust/userio-read-store/src/attachment_upsert_source_tests.rs',
    'rust/userio-read-store/src/max_attachment_ordinal_plan.rs',
    'rust/userio-read-store/src/max_attachment_ordinal_plan_tests.rs',
    'rust/userio-read-store/src/semantic_provider_http_agents.rs',
    'rust/userio-read-store/src/summary_maintenance_proposal_compose.rs',
    'rust/userio-read-store/src/summary_maintenance_proposal_compose_tests.rs',
    'rust/userio-read-store/src/workspace_event_backfill_candidate.rs',
    'rust/userio-read-store/src/workspace_event_backfill_candidate_tests.rs',
    'rust/userio-read-store/src/workspace_queued_at_migration.rs',
    'rust/userio-read-store/src/workspace_queued_at_migration_tests.rs',
    'rust/userio-read-store/src/configured_gmail_registration_observation.rs',
    'rust/userio-read-store/src/inbound_message_metadata_merge.rs',
    'rust/userio-read-store/src/inbound_message_metadata_merge_tests.rs',
    'rust/userio-read-store/src/inbound_message_mutation_source.rs',
    'rust/userio-read-store/src/inbound_message_mutation_source_tests.rs',
    'rust/userio-read-store/src/configured_sms_worker_step.rs',
    'rust/userio-read-store/src/inbound_message_key_occupancy.rs',
    'rust/userio-read-store/src/inbound_message_key_occupancy_tests.rs',
    'rust/userio-read-store/src/semantic_provider_tls_custody.rs',
    'rust/userio-read-store/src/workspace_policy_proposal_compose.rs',
    'rust/userio-read-store/src/workspace_policy_proposal_compose_tests.rs',
    'rust/userio-read-store/src/create_conversation_readback.rs',
    'rust/userio-read-store/src/create_conversation_readback_tests.rs',
    'rust/userio-read-store/src/workspace_eligibility_candidate.rs',
    'rust/userio-read-store/src/workspace_eligibility_candidate_tests.rs',
    'rust/userio-read-store/src/configured_sms_history_read.rs',
    'rust/userio-read-store/src/create_conversation_insert_source.rs',
    'rust/userio-read-store/src/create_conversation_insert_source_tests.rs',
    'rust/userio-read-store/src/create_conversation_key_candidate.rs',
    'rust/userio-read-store/src/create_conversation_key_candidate_tests.rs',
    'rust/userio-read-store/src/historical_key_retained_projection.rs',
    'rust/userio-read-store/src/historical_key_retained_projection_tests.rs',
    'rust/userio-read-store/src/semantic_provider_ca_metadata.rs',
    'rust/userio-read-store/src/semantic_provider_client_spec.rs',
    'rust/userio-read-store/src/configured_sms_provider_config.rs',
    'rust/userio-read-store/src/contact_address_alias_read.rs',
    'rust/userio-read-store/src/contact_address_alias_read_tests.rs',
    'rust/userio-read-store/src/inbound_conversation_resolution.rs',
    'rust/userio-read-store/src/inbound_conversation_resolution_tests.rs',
    'rust/userio-read-store/src/legacy_conversation_kind_proposal.rs',
    'rust/userio-read-store/src/legacy_conversation_kind_proposal_tests.rs',
    'rust/userio-read-store/src/conversation_key_read.rs',
    'rust/userio-read-store/src/conversation_key_read_tests.rs',
    'rust/userio-read-store/src/legacy_fixed_conversion_sql.rs',
    'rust/userio-read-store/src/legacy_fixed_conversion_sql_tests.rs',
    'rust/userio-read-store/src/legacy_telegram_peer_recovery.rs',
    'rust/userio-read-store/src/legacy_telegram_peer_recovery_tests.rs',
    'rust/userio-read-store/src/phone_key_fallback_selection.rs',
    'rust/userio-read-store/src/phone_key_fallback_selection_tests.rs',
    'rust/userio-read-store/src/semantic_embedding_selection.rs',
    'rust/userio-read-store/src/semantic_provider_credential_custody.rs',
    'rust/userio-read-store/src/configured_sms_enrollment_observation.rs',
    'rust/userio-read-store/src/configured_sms_enrollment_observation_tests.rs',
    'rust/userio-read-store/src/legacy_ordinary_conversion_plan.rs',
    'rust/userio-read-store/src/legacy_ordinary_conversion_plan_tests.rs',
    'rust/userio-read-store/src/registered_native_sms_account.rs',
    'rust/userio-read-store/src/registered_native_sms_account_tests.rs',
    'rust/userio-read-store/src/semantic_state_transition_candidate.rs',
    'rust/userio-read-store/src/semantic_state_transition_candidate_tests.rs',
    'rust/userio-read-store/src/earliest_owner_bootstrap_observation.rs',
    'rust/userio-read-store/src/earliest_owner_bootstrap_observation_tests.rs',
    'rust/userio-read-store/src/legacy_account_ref_recovery.rs',
    'rust/userio-read-store/src/legacy_account_ref_recovery_tests.rs',
    'rust/userio-read-store/src/semantic_chunk_resume_plan.rs',
    'rust/userio-read-store/src/semantic_chunk_resume_plan_tests.rs',
    'rust/userio-read-store/src/semantic_index_result_reduction.rs',
    'rust/userio-read-store/src/semantic_index_result_reduction_tests.rs',
    'rust/userio-read-store/src/semantic_checkpoint_frontier.rs',
    'rust/userio-read-store/src/semantic_checkpoint_frontier_tests.rs',
    'rust/userio-read-store/src/ordinary_postbase_fixed_constructor.rs',
    'rust/userio-read-store/src/ordinary_postbase_fixed_constructor_tests.rs',
    'rust/userio-read-store/src/semantic_query_request.rs',
    'rust/userio-read-store/src/semantic_status_projection.rs',
    'rust/userio-read-store/src/semantic_status_projection_tests.rs',
    'rust/userio-read-store/src/read_configured_semantic_admission.rs',
    'rust/userio-read-store/src/semantic_backfill_batch_plan.rs',
    'rust/userio-read-store/src/semantic_backfill_batch_plan_tests.rs',
    'rust/userio-read-store/src/semantic_namespace_observation.rs',
    'rust/userio-read-store/src/semantic_namespace_observation_tests.rs',
    'rust/userio-read-store/src/semantic_queue_reconcile_plan.rs',
    'rust/userio-read-store/src/semantic_queue_reconcile_plan_tests.rs',
    'rust/userio-read-store/src/semantic_trigger_stage.rs',
    'rust/userio-read-store/src/semantic_trigger_stage_tests.rs',
    'rust/userio-read-store/src/task_endpoint_metadata_additive.rs',
    'rust/userio-read-store/src/task_immutable_trigger_schema.rs',
    'rust/userio-read-store/src/task_immutable_trigger_schema_tests.rs',
    'rust/userio-read-store/src/semantic_v1_base_schema.rs',
    'rust/userio-read-store/src/semantic_v1_base_schema_tests.rs',
    'rust/userio-read-store/src/semantic_v2_base_schema.rs',
    'rust/userio-read-store/src/semantic_v2_base_schema_tests.rs',
    'rust/userio-read-store/src/search_retained_exact_handler.rs',
    'rust/userio-read-store/src/search_retained_exact_handler_tests.rs',
    'rust/userio-read-store/src/search_text_coverage_cache.rs',
    'rust/userio-read-store/src/search_text_coverage_cache_tests.rs',
    'rust/userio-read-store/src/secretary_metadata_additive.rs',
    'rust/userio-read-store/src/secretary_metadata_additive_tests.rs',
    'rust/userio-read-store/src/task_mandate_operations_base_schema.rs',
    'rust/userio-read-store/src/task_mandate_operations_base_schema_tests.rs',
    'rust/userio-read-store/src/task_mandate_qualification_claims_base_schema.rs',
    'rust/userio-read-store/src/task_mandate_qualification_claims_base_schema_tests.rs',
    'rust/userio-read-store/src/workspace_batches_base_schema.rs',
    'rust/userio-read-store/src/workspace_batches_base_schema_tests.rs',
    'rust/userio-read-store/src/contact_address_alias_base_schema.rs',
    'rust/userio-read-store/src/contact_address_alias_base_schema_tests.rs',
    'rust/userio-read-store/src/reconciliation_lease_base_schema.rs',
    'rust/userio-read-store/src/reconciliation_lease_base_schema_tests.rs',
    'rust/userio-read-store/src/search_coverage_configuration.rs',
    'rust/userio-read-store/src/search_coverage_configuration_tests.rs',
    'rust/userio-read-store/src/webhook_settings_base_schema.rs',
    'rust/userio-read-store/src/webhook_settings_base_schema_tests.rs',
    'rust/userio-read-store/src/ai_search_settings_base_schema.rs',
    'rust/userio-read-store/src/ai_search_settings_base_schema_tests.rs',
    'rust/userio-read-store/src/identity_rule_route_base_schema.rs',
    'rust/userio-read-store/src/identity_rule_route_base_schema_tests.rs',
    'rust/userio-read-store/src/auth_additive_schema_migration.rs',
    'rust/userio-read-store/src/auth_additive_schema_migration_tests.rs',
    'rust/userio-read-store/src/auth_base_schema.rs',
    'rust/userio-read-store/src/auth_base_schema_tests.rs',
    'rust/userio-read-store/src/read_configured_search_admission.rs',
    'rust/userio-read-store/src/read_configured_search_admission_tests.rs',
    'rust/userio-read-store/src/summary_anchor_order.rs',
    'rust/userio-read-store/src/summary_anchor_order_tests.rs',
    'rust/userio-read-store/src/workspace_claims_base_schema.rs',
    'rust/userio-read-store/src/workspace_claims_base_schema_tests.rs',
    'rust/userio-read-store/src/workspace_triage_base_schema.rs',
    'rust/userio-read-store/src/workspace_triage_base_schema_tests.rs',
    'rust/userio-read-store/src/search_routing.rs',
    'rust/userio-read-store/src/secretary_store_get.sql',
    'rust/userio-read-store/src/secretary_store_list.sql',
    'rust/userio-read-store/src/secretary_migration_copy_intermediate_additive.sql',
    'rust/userio-read-store/src/secretary_migration_copy_pre_additive.sql',
    'rust/userio-read-store/src/secretary_schema_migration.rs',
    'rust/userio-read-store/src/secretary_schema_migration_tests.rs',
    'rust/userio-read-store/src/secretary_store_read.rs',
    'rust/userio-read-store/src/sms_read_adapter.rs',
    'rust/userio-read-store/src/sqlite_index_overhead_migration.rs',
    'rust/userio-read-store/src/sms_read_sdk_bridge.rs',
    'rust/userio-read-store/src/source_cursor_read.rs',
    'rust/userio-read-store/src/source_cursor_read_tests.rs',
    'rust/userio-read-store/src/telegram_delivery_hint.rs',
    'rust/userio-read-store/src/telegram_state_schema_migration.rs',
    'rust/userio-read-store/src/telegram_state_schema_migration_tests.rs',
    'rust/userio-read-store/src/telegram_delivery_hint_anchor.sql',
    'rust/userio-read-store/src/telegram_delivery_hint_competing.sql',
    'rust/userio-read-store/src/telegram_delivery_hint_scope.sql',
    'rust/userio-read-store/src/verified_raw_ai_preference_tests.rs',
    'rust/userio-read-store/src/verified_raw_analysis_policy_tests.rs',
    'rust/userio-read-store/src/verified_raw_capability_preferences_tests.rs',
    'rust/userio-read-store/src/verified_raw_read.rs',
    'rust/userio-read-store/src/verified_raw_send_preference_tests.rs',
    'rust/userio-read-store/src/verified_read_admission.rs',
    'rust/userio-read-store/src/verified_read_admission_tests.rs',
    'rust/userio-read-store/src/visitor_reuse_effect.rs',
    'rust/userio-read-store/src/vk_captured_adapter.rs',
    'rust/userio-read-store/src/vk_captured_projection.rs',
    'rust/userio-read-store/src/vk_connector_v1_bridge.rs',
    'rust/userio-read-store/src/web_session_cookie.rs',
    'rust/userio-read-store/src/web_session_projection.rs',
    'rust/userio-read-store/src/web_session_stage_fixture.rs',
    'rust/userio-read-store/src/web_ticket_redemption_plan.rs',
    'rust/userio-read-store/src/web_ticket_redemption_plan_tests.rs',
    'rust/userio-read-store/src/web_ticket_transaction_fixture_tests.rs',
    'rust/userio-read-store/src/whatsapp_captured_read.rs',
    'rust/userio-read-store/src/whatsapp_queue_read.rs',
    'rust/userio-read-store/src/workspace_chat_policy.rs',
    'rust/userio-read-store/src/workspace_chat_policy_reader.rs',
    'rust/userio-read-store/src/workspace_draft_request.rs',
    'rust/userio-read-store/src/workspace_events_additive_migration.rs',
    'rust/userio-read-store/src/workspace_events_head.sql',
    'rust/userio-read-store/src/workspace_events_page.sql',
    'rust/userio-read-store/src/workspace_events_read.rs',
    'rust/userio-read-store/src/workspace_policy_negative_migration.rs',
    'rust/userio-read-store/src/workspace_policy_negative_migration_tests.rs',
    'rust/userio-read-store/src/workspace_secretary_base_schema.rs',
    'rust/userio-read-store/src/workspace_secretary_base_schema_tests.rs',
    'rust/userio-read-store/src/contact_address_alias_bind.rs',
    'rust/userio-read-store/src/contact_address_alias_bind.sql',
    'rust/userio-read-store/src/contact_address_alias_bind_readback.sql',
    'rust/userio-read-store/src/contact_address_alias_bind_tests.rs',
    'rust/userio-read-store/src/conversation_account_pin.rs',
    'rust/userio-read-store/src/conversation_account_pin.sql',
    'rust/userio-read-store/src/conversation_account_pin_tests.rs',
    'rust/userio-read-store/src/conversation_delete_local.rs',
    'rust/userio-read-store/src/conversation_delete_local_alias.sql',
    'rust/userio-read-store/src/conversation_delete_local_conversation_secretary_jobs.sql',
    'rust/userio-read-store/src/conversation_delete_local_conversation_summaries.sql',
    'rust/userio-read-store/src/conversation_delete_local_conversations.sql',
    'rust/userio-read-store/src/conversation_delete_local_drafts.sql',
    'rust/userio-read-store/src/conversation_delete_local_events.sql',
    'rust/userio-read-store/src/conversation_delete_local_exists.sql',
    'rust/userio-read-store/src/conversation_delete_local_messages.sql',
    'rust/userio-read-store/src/conversation_delete_local_poll_observations_v1.sql',
    'rust/userio-read-store/src/conversation_delete_local_protected.sql',
    'rust/userio-read-store/src/conversation_delete_local_remaining_chat.sql',
    'rust/userio-read-store/src/conversation_delete_local_remaining_event.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_chat_rules.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_claim_log.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_claims.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_events.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_exclusions.sql',
    'rust/userio-read-store/src/conversation_delete_local_workspace_triage.sql',
    'rust/userio-read-store/src/conversation_identity_lookup.sql',
    'rust/userio-read-store/src/draft_max_nonce_pin.rs',
    'rust/userio-read-store/src/draft_max_nonce_pin_select.sql',
    'rust/userio-read-store/src/draft_max_nonce_pin_tests.rs',
    'rust/userio-read-store/src/draft_max_nonce_pin_update.sql',
    'rust/userio-read-store/src/draft_whatsapp_connector_pin.rs',
    'rust/userio-read-store/src/draft_whatsapp_connector_pin_select.sql',
    'rust/userio-read-store/src/draft_whatsapp_connector_pin_tests.rs',
    'rust/userio-read-store/src/draft_whatsapp_connector_pin_update.sql',
    'rust/userio-read-store/src/local_mark_seen_observe.sql',
    'rust/userio-read-store/src/local_mark_seen_store.rs',
    'rust/userio-read-store/src/local_mark_seen_store_tests.rs',
    'rust/userio-read-store/src/local_read_range_observe.sql',
    'rust/userio-read-store/src/local_read_range_receipt.rs',
    'rust/userio-read-store/src/mcp_channels_read_plain.rs',
    'rust/userio-read-store/src/owner_ai_preference_write.sql',
    'rust/userio-read-store/src/owner_ai_preference_write_tests.rs',
    'rust/userio-read-store/src/owner_reading_preference_tests.rs',
    'rust/userio-read-store/src/owner_reading_preference_write.sql',
    'rust/userio-read-store/src/owner_send_preference_value.sql',
    'rust/userio-read-store/src/primary_mcp_admission.rs',
    'rust/userio-read-store/src/primary_mcp_read_body.rs',
    'rust/userio-read-store/src/primary_mcp_principal.rs',
    'rust/userio-read-store/src/primary_mcp_runtime_methods.rs',
    'rust/userio-read-store/src/telegram_registry_capability_transport.rs',
    'rust/userio-read-store/src/workspace_automatic_preflight.rs',
    'rust/userio-read-store/src/workspace_automatic_preflight_contract.rs',
    'rust/userio-read-store/src/workspace_chat_setting_effect.rs',
    'rust/userio-read-store/src/workspace_chat_setting_effect_tests.rs',
    'rust/userio-read-store/src/workspace_chat_setting_effect_account.sql',
    'rust/userio-read-store/src/workspace_chat_setting_effect_default.sql',
    'rust/userio-read-store/src/workspace_chat_setting_effect_scope.sql',
    'rust/userio-read-store/src/workspace_claim_transition.rs',
    'rust/userio-read-store/src/workspace_claim_transition_log.sql',
    'rust/userio-read-store/src/workspace_claim_transition_tests.rs',
    'rust/userio-read-store/src/workspace_claim_transition_update.sql',
    'rust/userio-read-store/src/workspace_default_effect.rs',
    'rust/userio-read-store/src/workspace_default_effect_tests.rs',
    'rust/userio-read-store/src/workspace_default_effect_bot_remaining.sql',
    'rust/userio-read-store/src/workspace_default_effect_denied_remaining.sql',
    'rust/userio-read-store/src/workspace_default_effect_selected.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect.rs',
    'rust/userio-read-store/src/workspace_exclusion_effect_conversation.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect_remaining_eligible.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect_revision.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect_rule.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect_target.sql',
    'rust/userio-read-store/src/workspace_exclusion_effect_tests.rs',
    'rust/userio-read-store/src/workspace_feedback_ignore.rs',
    'rust/userio-read-store/src/workspace_feedback_ignore_exclusion.sql',
    'rust/userio-read-store/src/workspace_feedback_ignore_retire.sql',
    'rust/userio-read-store/src/workspace_feedback_ignore_revision.sql',
    'rust/userio-read-store/src/workspace_feedback_ignore_rule.sql',
    'rust/userio-read-store/src/workspace_triage_begin.rs',
    'rust/userio-read-store/src/workspace_triage_begin_insert.sql',
    'rust/userio-read-store/src/workspace_triage_begin_retry.sql',
    'rust/userio-read-store/src/workspace_triage_begin_tests.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_complete.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_complete_tests.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_observe.sql',
    'rust/userio-read-store/src/workspace_triage_feedback_store.rs',
    'rust/userio-read-store/src/workspace_triage_feedback_store_tests.rs',
    'rust/userio-read-store/src/workspace_triage_setting_effect.rs',
    'rust/userio-read-store/src/workspace_triage_setting_effect_exact.sql',
    'rust/userio-read-store/src/workspace_triage_setting_effect_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_backup_destination.rs',
    'rust/userio-read-store/src/private_path_writer_wal_backup_destination_tests.rs',
    'rust/userio-read-store/src/legacy_account_ref_effect.rs',
    'rust/userio-read-store/src/legacy_account_ref_effect_accounts.sql',
    'rust/userio-read-store/src/legacy_account_ref_effect_conversations.sql',
    'rust/userio-read-store/src/legacy_account_ref_effect_tests.rs',
    'rust/userio-read-store/src/legacy_account_ref_effect_update.sql',
    'rust/userio-read-store/src/primary_mcp_triage_write.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_effect.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_effect_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_constructor_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_contact_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_history_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_source_cursor_tests.rs',
    'rust/userio-read-store/src/workspace_event_backfill_effect.rs',
    'rust/userio-read-store/src/workspace_event_backfill_effect_candidates.sql',
    'rust/userio-read-store/src/workspace_event_backfill_effect_tests.rs',
    'rust/userio-read-store/src/configured_max_poll_source.rs',
    'rust/userio-read-store/src/configured_max_vault_source.rs',
    'rust/userio-read-store/src/configured_max_record_source.rs',
    'rust/userio-read-store/src/configured_max_vault_source_tests.rs',
    'rust/userio-read-store/src/configured_max_tls_source.rs',
    'rust/userio-read-store/src/configured_max_tls_source_tests.rs',
    'rust/userio-read-store/src/primary_write_transaction.rs',
    'rust/userio-read-store/src/private_path_writer_wal_constructor.rs',
    'rust/userio-read-store/src/workspace_policy_effect.rs',
    'rust/userio-read-store/src/workspace_policy_effect_classification.sql',
    'rust/userio-read-store/src/workspace_policy_effect_eligibility_negative.sql',
    'rust/userio-read-store/src/workspace_policy_effect_eligibility_positive.sql',
    'rust/userio-read-store/src/workspace_policy_effect_expected_chats.sql',
    'rust/userio-read-store/src/workspace_policy_effect_tests.rs',
    'rust/userio-read-store/src/summary_maintenance_delete.sql',
    'rust/userio-read-store/src/summary_maintenance_effect.rs',
    'rust/userio-read-store/src/summary_maintenance_effect_tests.rs',
    'rust/userio-read-store/src/summary_maintenance_update.sql',
    'rust/userio-read-store/src/gmail_imap_tls.rs',
    'rust/userio-read-store/src/gmail_imap_wire.rs',
    'rust/userio-read-store/src/gmail_imap_wire_tests.rs',
    'rust/userio-read-store/src/primary_draft_status.rs',
    'rust/userio-read-store/src/private_path_writer_staged_operator.rs',
    'rust/userio-read-store/src/private_path_writer_wal_restore.rs',
    'rust/userio-read-store/src/search_initial_marker.sql',
    'rust/userio-read-store/src/sqlite_index_version_marker.sql',
    'rust/userio-read-store/src/configured_connected_vault.rs',
    'rust/userio-read-store/src/configured_explicit_ca_source.rs',
    'rust/userio-read-store/src/configured_gmail_connected_source.rs',
    'rust/userio-read-store/src/configured_gmail_connected_vault.rs',
    'rust/userio-read-store/src/configured_gmail_connected_slot.rs',
    'rust/userio-read-store/src/configured_gmail_connected_vault_tests.rs',
    'rust/userio-read-store/src/configured_inbound_write.rs',
    'rust/userio-read-store/src/configured_inbound_account_scope.rs',
    'rust/userio-read-store/src/configured_inbound_write_tests.rs',
    'rust/userio-read-store/src/gmail_connected_mime.rs',
    'rust/userio-read-store/src/gmail_connected_mime_tests.rs',
    'rust/userio-read-store/src/gmail_smtp_tls.rs',
    'rust/userio-read-store/src/gmail_smtp_wire.rs',
    'rust/userio-read-store/src/gmail_smtp_wire_tests.rs',
    'rust/userio-read-store/src/gmail_tls_context.rs',
    'rust/userio-read-store/src/owner_legacy_conversion_effect.rs',
    'rust/userio-read-store/src/primary_approved_replay.rs',
    'rust/userio-read-store/src/primary_approved_replay_journal.sql',
    'rust/userio-read-store/src/primary_mcp_activated_effect.rs',
    'rust/userio-read-store/src/private_path_writer_staged_activation.rs',
    'rust/userio-read-store/src/configured_gmail_ingress_stage_tests.rs',
    'rust/userio-read-store/src/configured_inbound_body.rs',
    'rust/userio-read-store/src/configured_inbound_cursor.rs',
    'rust/userio-read-store/src/configured_inbound_page.rs',
    'rust/userio-read-store/src/configured_inbound_page_provider_tests.rs',
    'rust/userio-read-store/src/configured_inbound_page_realtime_tests.rs',
    'rust/userio-read-store/src/configured_inbound_page_tests.rs',
    'rust/userio-read-store/src/configured_inbound_workspace.rs',
    'rust/userio-read-store/src/configured_max_ingress_stage_tests.rs',
    'rust/userio-read-store/src/inbound_body_edit.sql',
    'rust/userio-read-store/src/inbound_body_placeholder.sql',
    'rust/userio-read-store/src/inbound_cursor_update.sql',
    'rust/userio-read-store/src/private_path_writer_activation_receipt.rs',
    'rust/userio-read-store/src/configured_connected_worker.rs',
    'rust/userio-read-store/src/configured_inbound_conversation.rs',
    'rust/userio-read-store/src/inbound_conversation_insert.sql',
    'rust/userio-read-store/src/primary_whatsapp_send.rs',
    'rust/userio-read-store/src/primary_whatsapp_send_reconcile.rs',
    'rust/userio-read-store/src/primary_whatsapp_send_tests.rs',
    'rust/userio-read-store/src/configured_inbound_attachment.rs',
    'rust/userio-read-store/src/inbound_attachment_stale_delete.sql',
    'rust/userio-read-store/src/inbound_conversation_kind_promote.sql',
    'rust/userio-read-store/src/primary_draft_mutation.rs',
    'rust/userio-read-store/src/primary_draft_mutation_tests.rs',
    'rust/userio-read-store/src/primary_original_send_state.rs',
    'rust/userio-read-store/src/primary_sms_reconcile.rs',
    'rust/userio-read-store/src/primary_sms_send.rs',
    'rust/userio-read-store/src/primary_sms_send_tests.rs',
    'rust/userio-read-store/src/configured_global_connected_poll_source.rs',
    'rust/userio-read-store/src/configured_inbound_listener_queue.rs',
    'rust/userio-read-store/src/configured_matrix_poll_ingress_tests.rs',
    'rust/userio-read-store/src/configured_post_ingress_consumer.rs',
    'rust/userio-read-store/src/inbound_listener_queue_insert.sql',
    'rust/userio-read-store/src/inbound_listener_queue_schema.sql',
    'rust/userio-read-store/src/inbound_listener_queue_terminal.sql',
    'rust/userio-read-store/src/native_raw_password_login.rs',
    'rust/userio-read-store/src/native_raw_self_principal.rs',
    'rust/userio-read-store/src/configured_telegram_inbound_source.rs',
    'rust/userio-read-store/src/configured_telegram_inbound_source_tests.rs',
    'rust/userio-read-store/src/native_raw_web_session.rs',
    'rust/userio-read-store/src/primary_mcp_workspace_claim.rs',
    'rust/userio-read-store/src/read_staged_direct_metadata.rs',
    'rust/userio-read-store/src/workspace_automatic_claim.rs',
    'rust/userio-read-store/src/workspace_automatic_claim_context.rs',
    'rust/userio-read-store/src/workspace_automatic_coalesce.sql',
    'rust/userio-read-store/src/workspace_automatic_member.sql',
    'rust/userio-read-store/src/workspace_automatic_pending.sql',
    'rust/userio-read-store/src/workspace_claim_acquire.sql',
    'rust/userio-read-store/src/workspace_claim_context_body.sql',
    'rust/userio-read-store/src/workspace_claim_context_summary_fence.sql',
    'rust/userio-read-store/src/configured_telegram_passive_control.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress_state.rs',
    'rust/userio-read-store/src/configured_telegram_voice_retry.rs',
    'rust/userio-read-store/src/configured_telegram_voice_download.rs',
    'rust/userio-read-store/src/configured_telegram_registry_voice_http.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_voice_download_tests.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress_tests.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress_metadata_tests.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress_outgoing_tests.rs',
    'rust/userio-read-store/src/configured_telegram_passive_ingress_voice_tests.rs',
    'rust/userio-read-store/src/native_raw_frontend.rs',
    'rust/userio-read-store/src/native_raw_workspace_claim.rs',
    'rust/userio-read-store/src/auto_reply_rules_read.sql',
    'rust/userio-read-store/src/auto_reply_schema.rs',
    'rust/userio-read-store/src/auto_reply_schema.sql',
    'rust/userio-read-store/src/native_raw_preferences_write.rs',
    'rust/userio-read-store/src/primary_direct_http_conversation.rs',
    'rust/userio-read-store/src/auto_reply_rule_delete.sql',
    'rust/userio-read-store/src/auto_reply_rule_insert.sql',
    'rust/userio-read-store/src/auto_reply_rule_mutation.rs',
    'rust/userio-read-store/src/auto_reply_rule_update.sql',
    'rust/userio-read-store/src/native_raw_auto_reply_rules.rs',
    'rust/userio-read-store/src/primary_direct_http_draft_patch.rs',
    'rust/userio-read-store/src/primary_direct_http_immediate_send.rs',
    'rust/userio-read-store/src/primary_direct_http_prepare.rs',
    'rust/userio-read-store/src/secretary_conversation_overview.rs',
    'rust/userio-read-store/src/native_raw_secretary_deep.rs',
    'rust/userio-read-store/src/native_raw_secretary_progress.rs',
    'rust/userio-read-store/src/secretary_deep_mutation.rs',
    'rust/userio-read-store/src/secretary_worker_progress.rs',
    'rust/userio-read-store/src/secretary_worker_progress_tests.rs',
    'rust/userio-read-store/src/configured_vk_personal_source.rs',
    'rust/userio-read-store/src/configured_vk_personal_history.rs',
    'rust/userio-read-store/src/configured_vk_personal_durable.rs',
    'rust/userio-read-store/src/mcp_literal_contact.rs',
    'rust/userio-read-store/src/native_raw_analysis_policy_write.rs',
    'rust/userio-read-store/src/native_raw_conversation_account_pin.rs',
    'rust/userio-read-store/src/primary_direct_http_read_through.rs',
    'rust/userio-read-store/src/context_preference_mutation.rs',
    'rust/userio-read-store/src/context_preference_mutation_tests.rs',
    'rust/userio-read-store/src/conversation_search_attachment_match.sql',
    'rust/userio-read-store/src/conversation_search_exact.rs',
    'rust/userio-read-store/src/conversation_search_exact.sql',
    'rust/userio-read-store/src/conversation_search_fuzzy.rs',
    'rust/userio-read-store/src/conversation_search_fuzzy_projection.sql',
    'rust/userio-read-store/src/mcp_account_onboarding.rs',
    'rust/userio-read-store/src/native_raw_context_preference_write.rs',
    'rust/userio-read-store/src/ai_settings_public.rs',
    'rust/userio-read-store/src/ai_settings_public_tests.rs',
    'rust/userio-read-store/src/configured_yandex_connected_source.rs',
    'rust/userio-read-store/src/create_conversation_effect.rs',
    'rust/userio-read-store/src/create_conversation_effect_tests.rs',
    'rust/userio-read-store/src/mcp_stored_messenger_history.rs',
    'rust/userio-read-store/src/native_raw_ai_settings_public.rs',
    'rust/userio-read-store/src/primary_direct_http_local_create.rs',
    'rust/userio-read-store/src/search_direct_message_fuzzy.rs',
    'rust/userio-read-store/src/native_raw_secretary_triage.rs',
    'rust/userio-read-store/src/search_conversation_exact.sql',
    'rust/userio-read-store/src/search_conversation_exact_attachment_arm.sql',
    'rust/userio-read-store/src/search_exact_conversation_lookup.rs',
    'rust/userio-read-store/src/search_literal_id_lookup.rs',
    'rust/userio-read-store/src/secretary_cached_triage.rs',
    'rust/userio-read-store/src/secretary_cached_triage_tests.rs',
    'rust/userio-read-store/src/configured_yandex_catalog.rs',
    'rust/userio-read-store/src/native_raw_workspace_automatic_triage.rs',
    'rust/userio-read-store/src/phone_archive_read.rs',
    'rust/userio-read-store/src/phone_archive_read_tests.rs',
    'rust/userio-read-store/src/phone_archive_stream.rs',
    'rust/userio-read-store/src/primary_company_fetch.rs',
    'rust/userio-read-store/src/call_audio_history_candidate_tests.rs',
    'rust/userio-read-store/src/diagnostic_chat_read.rs',
    'rust/userio-read-store/src/diagnostic_chat_rows.rs',
    'rust/userio-read-store/src/diagnostic_chat_rows_tests.rs',
    'rust/userio-read-store/src/native_frontend_routes.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/diagnostic.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/direct_webhook_status.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/personal_tokens.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/personal_tokens_fixture.json',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/profile_shares.rs',
    'rust/userio-read-store/src/native_raw_configured_transport_tests/source_upload_status.rs',
    'rust/userio-read-store/src/owner_personal_token_list.rs',
    'rust/userio-read-store/src/owner_personal_token_list.sql',
    'rust/userio-read-store/src/phone_archive_legacy_history.rs',
    'rust/userio-read-store/src/phone_archive_legacy_history_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_account_shell_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_help_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_max_history_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_vk_history_tests.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_raw_yandex_history_tests.rs',
    'rust/userio-read-store/src/read_configured_metadata_target.rs',
    'rust/userio-read-store/src/retained_contact_check.rs',
    'rust/userio-read-store/src/retained_contact_check_tests.rs',
    'rust/userio-read-store/src/sms_account_event_page.rs',
    'rust/userio-read-store/src/sms_account_event_page_tests.rs',
    'rust/userio-read-store/src/source_upload_status.rs',
    'rust/userio-read-store/src/source_upload_status_http.rs',
    'rust/userio-read-store/src/source_upload_status_tests.rs',
    'rust/userio-read-store/src/vk_personal_doc_mime.rs',
    'rust/userio-read-store/src/vk_personal_doc_mime_registry.rs',
    'rust/userio-read-store/src/vk_personal_history_cursor.rs',
    'rust/userio-read-store/src/vk_personal_refresh_projection.rs',
    'rust/userio-read-store/src/workspace_webhook_payload.rs',
    'rust/userio-read-store/src/workspace_webhook_payload_tests.rs',
)
BACKEND_NATIVE_PROVIDER_HTTP_HASH_PATHS = (
    'rust/userio-provider-http/Cargo.toml',
    'rust/userio-provider-http/Cargo.lock',
    'rust/userio-provider-http/src/lib.rs',
    'rust/userio-provider-http/src/matrix_gap.rs',
    'rust/userio-provider-http/src/matrix_original_timeline.rs',
    'rust/userio-provider-http/src/matrix_gap_tests.rs',
    'rust/userio-provider-http/src/sms_inbound.rs',
    'rust/userio-provider-http/src/sms_original_status.rs',
    'rust/userio-provider-http/src/whatsapp_queue.rs',
    'rust/userio-provider-http/src/whatsapp_original_status.rs',
    'rust/userio-provider-http/src/semantic_endpoint_contract.rs',
    'rust/userio-provider-http/src/registry_http_process_source.rs',
    'rust/userio-provider-http/src/registry_http_process_source_tests.rs',
    'rust/userio-provider-http/src/http_endpoint_shape.rs',
    'rust/userio-provider-http/src/registry_http_config.rs',
    'rust/userio-provider-http/src/registry_http_config_tests.rs',
    'rust/userio-provider-http/src/semantic_http_agent.rs',
    'rust/userio-provider-http/src/semantic_tls_contract.rs',
    'rust/userio-provider-http/src/matrix_text_send.rs',
    'rust/userio-provider-http/src/sms_text_send.rs',
    'rust/userio-provider-http/src/telegram_source_reply.rs',
    'rust/userio-provider-http/src/telegram_source_reply_tests.rs',
    'rust/userio-provider-http/src/telegram_reconcile.rs',
    'rust/userio-provider-http/src/telegram_reconcile_tests.rs',
    'rust/userio-provider-http/src/vk_history.rs',
    'rust/userio-provider-http/src/vk_history_tests.rs',
    'rust/userio-provider-http/src/whatsapp_text_send.rs',
    'rust/userio-provider-http/src/voice_stt_http.rs',
    'rust/userio-provider-http/src/voice_stt_http_tests.rs',
    'rust/userio-provider-http/src/voice_tts_http.rs',
    'rust/userio-provider-http/src/voice_tts_http_tests.rs',
    'rust/userio-provider-http/src/voice_llm_http.rs',
    'rust/userio-provider-http/src/voice_llm_http_tests.rs',
)
BACKEND_NATIVE_MAX_HASH_PATHS = (
    'rust/userio-max-adapter/Cargo.lock',
    'rust/userio-max-adapter/Cargo.toml',
    'rust/userio-max-adapter/src/bound_catalog.rs',
    'rust/userio-max-adapter/src/bound_history.rs',
    'rust/userio-max-adapter/src/catchup_state.rs',
    'rust/userio-max-adapter/src/catchup_state_tests.rs',
    'rust/userio-max-adapter/src/ingress_metadata.rs',
    'rust/userio-max-adapter/src/ingress_metadata_tests.rs',
    'rust/userio-max-adapter/src/lib.rs',
    'rust/userio-max-adapter/src/max_original_readback.rs',
    'rust/userio-max-adapter/src/max_session.rs',
    'rust/userio-max-adapter/src/max_web_socket.rs',
    'rust/userio-max-adapter/src/max_web_socket_tests.rs',
    'rust/userio-max-adapter/src/max_wire.rs',
    'rust/userio-max-adapter/src/max_wire_lz4.rs',
    'rust/userio-max-adapter/src/max_wire_values.rs',
    'rust/userio-max-adapter/src/max_selected_tls.rs',
    'rust/userio-max-adapter/src/max_personal_poll.rs',
    'rust/userio-max-adapter/src/max_sticker_metadata.rs',
    'rust/userio-max-adapter/src/messenger_history_page.rs',
    'rust/userio-max-adapter/src/messenger_history_projection.rs',
    'rust/userio-max-adapter/src/personal_ingress.rs',
)
BACKEND_NATIVE_YANDEX_HASH_PATHS = (
    'rust/userio-yandex-adapter/Cargo.lock',
    'rust/userio-yandex-adapter/Cargo.toml',
    'rust/userio-yandex-adapter/src/delivery_readback.rs',
    'rust/userio-yandex-adapter/src/delivery_readback_match.rs',
    'rust/userio-yandex-adapter/src/lib.rs',
    'rust/userio-yandex-adapter/src/selected_tls.rs',
)
BACKEND_NATIVE_SERVER_HASH_PATHS = (
    NATIVE_SERVER_PACKAGING_MARKER,
    'rust/userio-native-server/Cargo.toml',
    'rust/userio-native-server/Cargo.lock',
    'rust/userio-native-server/src/lib.rs',
    'rust/userio-native-server/src/main.rs',
    'rust/userio-native-server/src/worker_lifecycle.rs',
    'rust/userio-native-server/src/owned_child.rs',
    'rust/userio-native-server/src/startup_effects.rs',
    'rust/userio-native-server/src/startup_effects_tests.rs',
    'rust/userio-native-server/src/private_request_context.rs',
    'rust/userio-native-server/src/private_request_context_tests.rs',
    'rust/userio-native-server/src/configured_raw_listener.rs',
    'rust/userio-native-server/src/configured_raw_listener_tests.rs',
    'rust/userio-native-server/src/voice_incoming_socket_plan.rs',
    'rust/userio-native-server/src/voice_incoming_socket_plan_tests.rs',
    'rust/userio-native-server/src/protected_descriptor_primitives.rs',
    'rust/userio-native-server/src/gmail_mailbox_config_custody.rs',
    'rust/userio-native-server/src/gmail_mailbox_identity.rs',
    'rust/userio-native-server/src/gmail_role_selection.rs',
    'rust/userio-native-server/src/gmail_poll_worker_schedule.rs',
    'rust/userio-native-server/src/gmail_account_list_custody.rs',
    'rust/userio-native-server/src/backend_process_config_custody.rs',
    'rust/userio-native-server/src/backend_process_config_custody_tests.rs',
    'rust/userio-native-server/src/backend_process_topology.rs',
    'rust/userio-native-server/src/worker_supervisor_stop.rs',
    'rust/userio-native-server/src/connected_poll_retry.rs',
    'rust/userio-native-server/src/connected_poll_retry_tests.rs',
    'rust/userio-native-server/src/connected_poll_schedule.rs',
    'rust/userio-native-server/src/connected_poll_schedule_tests.rs',
    'rust/userio-native-server/src/voice_runtime_selection.rs',
    'rust/userio-native-server/src/voice_runtime_selection_tests.rs',
    'rust/userio-native-server/src/process_bootstrap_selection.rs',
    'rust/userio-native-server/src/process_bootstrap_selection_tests.rs',
    'rust/userio-native-server/src/request_inflight.rs',
    'rust/userio-native-server/src/request_inflight_tests.rs',
    'rust/userio-native-server/src/worker_lifecycle_tests.rs',
    'rust/userio-native-server/src/worker_supervisor.rs',
    'rust/userio-native-server/src/worker_supervisor_tests.rs',
    NATIVE_READ_STORE_MARKER,
    SMS_NATIVE_PROVIDER_MARKER,
    'rust/userio-native-server/src/receiver_finally.rs',
    'rust/userio-native-server/src/receiver_finally_tests.rs',
    'rust/userio-native-server/src/receiver_write_deadline.rs',
    'rust/userio-native-server/src/receiver_write_deadline_tests.rs',
    'rust/userio-native-server/src/read_store_startup.rs',
    'rust/userio-native-server/src/sms_native_provider_selection.rs',
) + BACKEND_NATIVE_READ_STORE_HASH_PATHS + BACKEND_NATIVE_PROVIDER_HTTP_HASH_PATHS + BACKEND_NATIVE_MAX_HASH_PATHS + BACKEND_NATIVE_YANDEX_HASH_PATHS
BACKEND_NATIVE_CORE_HASH_PATHS = (
    'src/universal_userio/account_connections.py',
    'src/universal_userio/sms_ingress.py',
    NATIVE_CORE_PACKAGING_MARKER,
    'src/universal_userio/rust_core_binding.py',
    'src/universal_userio/connector_capabilities.py',
    'src/universal_userio/connector_source.py',
    'src/universal_userio/max_ingress.py',
    'src/universal_userio/channels/matrix.py', 'src/universal_userio/matrix_yandex_projection.py',
    'src/universal_userio/group_create_receipt.py', 'src/universal_userio/telegram_member_readback.py',
    'rust/userio-core/Cargo.toml', 'rust/userio-core/Cargo.lock',
    'rust/userio-core/src/archive_timeline.rs', 'rust/userio-core/src/archive_wav.rs',
    'rust/userio-core/src/bin/userio-core.rs', 'rust/userio-core/src/command.rs',
    'rust/userio-core/src/attachment_presentation.rs',
    'rust/userio-core/src/connector_capabilities.rs',
    'rust/userio-core/src/connector_person_profile.rs',
    'rust/userio-core/src/contact_projection.rs', 'rust/userio-core/src/context_budget.rs',
    'rust/userio-core/src/draft_edit_transition.rs',
    'rust/userio-core/src/draft_rejection_transition.rs',
    'rust/userio-core/src/restricted_route_policy.rs',
    'rust/userio-core/src/restricted_route_policy_tests.rs',
    'rust/userio-core/src/mcp_search_boundary.rs',
    'rust/userio-core/src/mcp_search_boundary_tests.rs',
    'rust/userio-core/src/mcp_read_catalog.rs',
    'rust/userio-core/src/mcp_read_catalog_tests.rs',
    'rust/userio-core/src/ascii_compare.rs',
    'rust/userio-core/src/inbound_auth_contract.rs',
    'rust/userio-core/src/inbound_auth_contract_tests.rs',
    'rust/userio-core/src/draft_formatting.rs', 'rust/userio-core/src/delivery_command.rs',
    'rust/userio-core/src/delivery_presentation.rs', 'rust/userio-core/src/delivery_state.rs',
    'rust/userio-core/src/group_create_receipt.rs',
    'rust/userio-core/src/lib.rs', 'rust/userio-core/src/limits.rs', 'rust/userio-core/src/mail_display.rs', 'rust/userio-core/src/peer_identity.rs',
    'rust/userio-core/src/poll_contract.rs',
    'rust/userio-core/src/poll_observation.rs',
    'rust/userio-core/src/question_acquire.rs',
    'rust/userio-core/src/read_contract.rs', 'rust/userio-core/src/scheduling.rs', 'rust/userio-core/src/search_distance.rs', 'rust/userio-core/src/semantic_chunk.rs',
    'rust/userio-core/src/source_projection.rs',
    'rust/userio-core/src/source_projection_command.rs', 'rust/userio-core/src/telegram_member_readback.rs',
    'rust/userio-core/src/mcp_compaction.rs',
    'rust/userio-core-python/Cargo.toml', 'rust/userio-core-python/Cargo.lock',
    'rust/userio-core-python/src/lib.rs',
    'rust/userio-core/src/live_history_header.rs',
    'rust/userio-core/src/live_history_identity_plan.rs',
    'rust/userio-core/src/historical_workspace_identity_plan.rs',
    'rust/userio-core/src/live_history_row_shape.rs',
    'rust/userio-core/src/live_history_row_shape_tests.rs',
    'rust/userio-core/src/voice_incoming_frame.rs',
    'rust/userio-core/src/voice_incoming_frame_tests.rs',
    'rust/userio-core/src/voice_incoming_receive.rs',
    'rust/userio-core/src/voice_incoming_receive_tests.rs',
    'rust/userio-core/src/connected_poll_schedule.rs',
    'rust/userio-core/src/connected_poll_retry.rs',
    'rust/userio-core/src/named_dot_route.rs',
    'rust/userio-core/src/named_dot_route_tests.rs',
    'rust/userio-core/src/primary_mcp_arguments.rs',
    'rust/userio-core/src/primary_mcp_transport.rs',
    'rust/userio-core/src/telegram_registry_response_reader.rs',
    'rust/userio-core/src/telegram_registry_response_reader_tests.rs',
    'rust/userio-core/src/telegram_registry_response.rs',
    'rust/userio-core/src/telegram_registry_response_tests.rs',
    'rust/userio-core/src/matrix_connected_ingress.rs',
    'rust/userio-core/src/search_fuzzy_driver.rs',
    'rust/userio-core/src/registry_http_endpoint_shape.rs',
    'rust/userio-core/src/registry_process_snapshot.rs',
    'rust/userio-core/src/connector_registry_config_metadata.rs',
    'rust/userio-core/src/connector_registry_config_metadata_tests.rs',
    'rust/userio-core/src/semantic_embedding_request.rs',
    'rust/userio-core/src/telegram_history_registry_selection.rs',
    'rust/userio-core/src/telegram_history_registry_selection_tests.rs',
    'rust/userio-core/src/telegram_source_readback.rs',
    'rust/userio-core/src/telegram_source_readback_tests.rs',
    'rust/userio-core/src/telegram_source_request_bound.rs',
    'rust/userio-core/src/telegram_source_request_bound_tests.rs',
    'rust/userio-core/src/telegram_event_observations.rs',
    'rust/userio-core/src/telegram_event_observations_tests.rs',
    'rust/userio-core/src/gmail_role_aliases.rs',
    'rust/userio-core/src/telegram_event_date.rs',
    'rust/userio-core/src/telegram_event_date_tests.rs',
    'rust/userio-core/src/telegram_event_message_metadata.rs',
    'rust/userio-core/src/telegram_event_message_metadata_tests.rs',
    'rust/userio-core/src/sms_native_history_inbox.rs',
    'rust/userio-core/src/telegram_native_event.rs',
    'rust/userio-core/src/telegram_native_event_tests.rs',
    'rust/userio-core/src/telegram_direct_frame.rs',
    'rust/userio-core/src/telegram_direct_frame_tests.rs',
    'rust/userio-core/src/inbox_envelope.rs',
    'rust/userio-core/src/inbox_envelope_tests.rs',
    'rust/userio-core/src/inbox_attachment_descriptors.rs',
    'rust/userio-core/src/inbox_attachment_descriptors_tests.rs',
    'rust/userio-core/src/inbox_content_normalization.rs',
    'rust/userio-core/src/inbox_content_normalization_tests.rs',
    'rust/userio-core/src/inbox_envelope_metadata.rs',
    'rust/userio-core/src/inbox_envelope_metadata_tests.rs',
    'rust/userio-core/src/matrix_sync_traversal.rs',
    'rust/userio-core/src/matrix_sync_traversal_tests.rs',
    'rust/userio-core/src/telegram_replay_prior.rs',
    'rust/userio-core/src/telegram_replay_prior_tests.rs',
    'rust/userio-core/src/sms_native_history.rs',
    'rust/userio-core/src/sms_native_history_tests.rs',
    'rust/userio-core/src/semantic_live_candidate.rs',
    'rust/userio-core/src/telegram_replay_readback.rs',
    'rust/userio-core/src/telegram_replay_readback_tests.rs',
    'rust/userio-core/src/telegram_replay_version.rs',
    'rust/userio-core/src/telegram_replay_version_tests.rs',
    'rust/userio-core/src/vk_registered_catchup.rs',
    'rust/userio-core/src/vk_registered_catchup_tests.rs',
    'rust/userio-core/src/semantic_qdrant_response.rs',
    'rust/userio-core/src/matrix_connected_metadata.rs',
    'rust/userio-core/src/matrix_connected_metadata_tests.rs',
    'rust/userio-core/src/semantic_embedding_response.rs',
    'rust/userio-core/src/semantic_embedding_response_tests.rs',
    'rust/userio-core/src/vk_ingestion_metadata.rs',
    'rust/userio-core/src/vk_ingestion_metadata_tests.rs',
    'rust/userio-core/src/historical_workspace_identity_plan_tests.rs',
    'rust/userio-core/src/guarded_delivery_resolution.rs',
    'rust/userio-core/src/search_presentation.rs',
    'rust/userio-core/src/search_hit_projection.rs',
    'rust/userio-core/src/search_hit_composition.rs',
    'rust/userio-core/src/search_normalized_terms.rs',
    'rust/userio-core/src/search_lexical_tail.rs',
    'rust/userio-core/src/search_casefold_table.rs',
    'rust/userio-core/src/search_casefold_table_part1.rs',
    'rust/userio-core/src/search_casefold_table_part2.rs',
    'rust/userio-core/src/search_casefold_table_part3.rs',
    'rust/userio-core/src/search_raw_normalize.rs',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.part2.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.part3.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/LICENSE',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/PROVENANCE.md',
    'rust/userio-core/src/search_score.rs',
    'rust/userio-core/src/search_fuzzy_rank.rs',
    'rust/userio-core/src/search_fuzzy_coordinator.rs',
    'rust/userio-core/src/search_html_text.rs',
    'rust/userio-core/src/search_html_lexer.rs',
    'rust/userio-core/src/search_provider_link.rs',
    'rust/userio-core-python/src/message_projection.rs',
    'rust/userio-core/src/adapter_read_sdk.rs',
    'rust/userio-core/src/read_startup_paths.rs',
    'rust/userio-core/src/chatgpt_body_projection.rs',
    'rust/userio-core/src/chat_export_caption.rs',
    'rust/userio-core/src/sms_message_projection.rs',
    'rust/userio-core/src/sms_gateway_inbound.rs',
    'rust/userio-core/src/sms_gateway_http_transport.rs',
    'rust/userio-core/src/sms_gateway_timestamp.rs',
    'rust/userio-core/src/dion_history_adapter.rs',
    'rust/userio-core/src/dion_history_connector_v1.rs',
    'rust/userio-core/src/email_read_adapter.rs',
    'rust/userio-core/src/gmail_poll_adapter.rs',
    'rust/userio-core/src/mail_read_sdk_bridge.rs',
    'rust/userio-core/src/matrix_adapter_core.rs',
    'rust/userio-core/src/matrix_bound_gap.rs',
    'rust/userio-core/src/matrix_yandex_adapter_commands.rs',
    'rust/userio-core/src/max_catalog_projection.rs',
    'rust/userio-core/src/native_email_read.rs',
    'rust/userio-core/src/native_himalaya_read.rs',
    'rust/userio-core/src/native_himalaya_sender.rs',
    'rust/userio-core/src/mcp_control.rs',
    'rust/userio-core/src/telegram_sdk_read.rs',
    'rust/userio-core/src/telegram_whatsapp_projection_commands.rs',
    'rust/userio-core/src/telegram_whatsapp_sdk.rs',
    'rust/userio-core/src/telemost_archive_resume.rs',
    'rust/userio-core/src/telemost_watch_tracks.rs',
    'rust/userio-core/src/telemost_stop_receipt.rs',
    'rust/userio-core/src/matrix_inbound_intake.rs',
    'rust/userio-core/src/telegram_terminal_missed.rs',
    'rust/userio-core/src/telegram_worker_lifecycle.rs',
    'rust/userio-core/src/question_phone_dialogue.rs',
    'rust/userio-core/src/matrix_call_lifecycle.rs',
    'rust/userio-core/src/telemost_metadata_adapter.rs',
    'rust/userio-core/src/telemost_metadata_http_bridge.rs',
    'rust/userio-core/src/telemost_metadata_projection.rs',
    'rust/userio-core/src/vk_message_text.rs',
    'rust/userio-core/src/whatsapp_read_adapter.rs',
    'rust/userio-core/src/whatsapp_original_readback.rs',
    'rust/userio-core/src/matrix_original_readback.rs',
    'rust/userio-core/src/yandex_messenger_adapter_core.rs',
    'rust/userio-core-python/src/archive_manifest_writer.rs',
    'rust/userio-core-python/src/archive_manifest_writer_binding.rs',
    'rust/userio-core-python/src/archive_manifest_writer_tests.rs',
    'rust/userio-core-python/src/archive_recording_packets.rs',
    'rust/userio-core-python/src/archive_recording_packets_binding.rs',
    'rust/userio-core-python/src/archive_recording_packets_tests.rs',
    'rust/userio-core-python/src/archive_track_fd.rs',
    'rust/userio-core-python/src/archive_track_fd_tests.rs',
    'rust/userio-core-python/src/archive_track_reservation.rs',
    'rust/userio-core-python/src/archive_track_reservation_tests.rs',
    'rust/userio-core-python/src/archive_track_writer.rs',
    'rust/userio-core-python/src/archive_track_writer_tests.rs',
    'rust/userio-core-python/src/voice_gateway_lifecycle_binding.rs',
    'rust/userio-core/src/voice_gateway_lifecycle.rs',
    'rust/userio-core/src/voice_gateway_lifecycle_tests.rs',
    'rust/userio-core-python/src/voice_prepared_registry_binding.rs',
    'rust/userio-core-python/src/voice_speech_pcm_binding.rs',
    'rust/userio-core/src/voice_prepared_registry.rs',
    'rust/userio-core/src/voice_prepared_registry_tests.rs',
    'rust/userio-core/src/voice_speech_pcm.rs',
    'rust/userio-core/src/voice_speech_wav.rs',
    'rust/userio-core/src/voice_speech_wav_tests.rs',
    'rust/userio-core/src/voice_resample.rs',
    'rust/userio-core/src/voice_resample_tests.rs',
    'rust/userio-core/src/voice_fixed_assets.rs',
    'rust/userio-core/src/voice_fixed_assets_tests.rs',
    'rust/userio-core-python/src/voice_fixed_assets_binding.rs',
    'rust/userio-core/src/voice_speech_pcm_tests.rs',
    'rust/userio-core/src/voice_incoming_media.rs',
    'rust/userio-core/src/voice_incoming_media_tests.rs',
    'rust/userio-core/src/voice_playback_packetizer.rs',
    'rust/userio-core/src/voice_playback_packetizer_tests.rs',
    'rust/userio-core/src/voice_wait_manifest.rs',
    'rust/userio-core/src/voice_wait_manifest_tests.rs',
    'rust/userio-core-python/src/voice_incoming_media_binding.rs',
    'rust/userio-core-python/src/voice_playback_packetizer_binding.rs',
    'rust/userio-core/src/voice_recognition_state.rs',
    'rust/userio-core/src/voice_recognition_state_tests.rs',
    'rust/userio-core-python/src/voice_recognition_state_binding.rs',
    'rust/userio-core/src/voice_control_dispatch.rs',
    'rust/userio-core/src/voice_control_dispatch_tests.rs',
    'rust/userio-core/src/voice_session_policy.rs',
    'rust/userio-core-python/src/voice_recording_close_binding.rs',
    'rust/userio-core-python/src/voice_turn_playback_gate_binding.rs',
    'rust/userio-core/src/voice_recording_close.rs',
    'rust/userio-core/src/voice_transcription_claim.rs',
    'rust/userio-core/src/voice_turn_playback_gate.rs',
    'rust/userio-core-python/src/voice_transcription_chunk_binding.rs',
    'rust/userio-core-python/src/voice_transcription_segments_binding.rs',
    'rust/userio-core/src/voice_transcription_chunk.rs',
    'rust/userio-core/src/voice_transcription_segments.rs',
    'rust/userio-core-python/src/telegram_connector_rpc_binding.rs',
    'rust/userio-core/src/telegram_passive_projection.rs',
    'rust/userio-core/src/telegram_passive_projection_tests.rs',
    'rust/userio-core-python/src/voice_sdk_turn_lifecycle_binding.rs',
    'rust/userio-core/src/voice_command_queue.rs',
    'rust/userio-core/src/voice_sdk_turn_lifecycle.rs',
    'rust/userio-core-python/src/voice_sdk_prompt_binding.rs',
    'rust/userio-core/src/voice_phrase_boundary.rs',
    'rust/userio-core/src/voice_sdk_prompt.rs',
    'rust/userio-core-python/src/voice_recognition_batch_binding.rs',
    'rust/userio-core-python/src/voice_speech_chunk_budget_binding.rs',
    'rust/userio-core-python/src/voice_turn_stream_state_binding.rs',
    'rust/userio-core/src/auto_reply_keyword.rs',
    'rust/userio-core/src/voice_recognition_batch.rs',
    'rust/userio-core/src/voice_speech_chunk_budget.rs',
    'rust/userio-core/src/voice_turn_stream_state.rs',
    'rust/userio-core-python/src/voice_hangup_request_binding.rs',
    'rust/userio-core-python/src/voice_reasoning_mode_binding.rs',
    'rust/userio-core-python/src/voice_recognition_quality_binding.rs',
    'rust/userio-core/src/voice_hangup_request.rs',
    'rust/userio-core/src/voice_reasoning_mode.rs',
    'rust/userio-core/src/voice_recognition_quality.rs',
    'rust/userio-core-python/src/voice_event_subscribers_binding.rs',
    'rust/userio-core-python/src/voice_terminal_plan_binding.rs',
    'rust/userio-core-python/src/voice_vad_detector_binding.rs',
    'rust/userio-core/src/voice_event_subscribers.rs',
    'rust/userio-core/src/voice_terminal_plan.rs',
    'rust/userio-core/src/voice_vad_detector.rs',
    'rust/userio-core-python/src/voice_question_custody_binding.rs',
    'rust/userio-core-python/src/voice_question_receipt_binding.rs',
    'rust/userio-core/src/voice_question_custody.rs',
    'rust/userio-core/src/voice_question_receipt.rs',
    'rust/userio-core-python/src/voice_question_admission_binding.rs',
    'rust/userio-core-python/src/voice_question_readback_binding.rs',
    'rust/userio-core-python/src/voice_question_utterance_binding.rs',
    'rust/userio-core/src/voice_question_admission.rs',
    'rust/userio-core/src/voice_question_readback.rs',
    'rust/userio-core/src/voice_question_utterance.rs',
    'rust/userio-core-python/src/voice_engine_plan_binding.rs',
    'rust/userio-core-python/src/voice_worker_boot_route_binding.rs',
    'rust/userio-core/src/voice_engine_plan.rs',
    'rust/userio-core/src/voice_worker_boot_route.rs',
    'rust/userio-core-python/src/voice_secretary_call_readback_binding.rs',
    'rust/userio-core/src/voice_secretary_call_readback.rs',
)


BACKEND_SOURCE_HASH_PATHS = tuple('src/universal_userio/' + f for f in (
    'static/index.html',
    'static/landing.html',
    'static/connect-accounts.html',
    'static/docs.html',
    'static/connect-mcp.html',
    'static/connect-phone.html',
    'static/assets/userio-onboarding.css',
    'static/assets/userio-onboarding-theme.js',
    'static/assets/index-BxuAv54N.js',
    'static/assets/index-DClPV7ZK.css',
    'static/assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2',
    'static/assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2',
    'static/assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2',
    'static/assets/geist-latin-wght-normal-BgDaEnEv.woff2',
    'static/assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2',
    'messenger.py', 'mcp_catalog.py', 'mcp_surface.py', 'service.py', 'http_api.py', 'agent_channel.py',
    'account_onboarding.py', 'account_operations.py', 'draft_formatting.py', 'mcp_annotations.py', 'question_coordination.py', 'question_runtime.py',
    'messenger_max.py', 'messenger_vk.py', 'scoped_permissions.py',
    'dion_auth.py', 'dion_chat.py', 'dion_calls.py', 'messenger_dion.py', 'source_projection.py',
    'delivery_receipt.py', 'delivery_reconciliation.py', 'provider_readback.py', 'gmail_ingress.py', 'channels/gmail.py', 'gmail_sent_reconciliation.py', 'channels/max_client.py', 'channels/whatsapp.py', 'channels/sms_gateway.py', 'store.py', 'adapters.py', 'inbound_connector.py', 'runtime.py',
    'voice/agentcall_phone_tts.py', 'messenger_telegram_mirror.py', 'channels/vk_personal.py', 'voice/agentcall_recording.py', 'voice/agentcall_incoming_protocol.py', 'voice/agentcall_realtime_bridge.py', 'voice/agentcall_gateway_lifecycle.py', 'voice/agentcall_prepared_registry.py', 'matrix_call_worker.py', 'telegram_connector_rpc.py', 'telegram_call_worker.py', 'voice/matrix_call_answer_worker.py', 'voice/agentcall_speech_pcm.py', 'voice/agentcall_dot.py', 'voice/agentcall_fixed_assets.py', 'voice/agentcall_recording_close.py', 'voice/agentcall_recording_transcribe.py', 'voice/agentcall_transcription_claim.py', 'voice/agentcall_turn_playback_gate.py', 'voice/agentcall_transcription_chunk.py', 'voice/agentcall_transcription_publication.py', 'voice/agentcall_transcription_segments.py', 'voice/agentcall_transport_frames.py', 'matrix_rtc_crypto.py', 'rust_core_binding.py', 'voice/agentcall_command_queue.py', 'voice/agentcall_fast_agent_worker.py', 'voice/agentcall_sdk_turn_lifecycle.py', 'voice/agentcall_voice_access.py', 'voice/agentcall_phrase_boundary.py', 'voice/agentcall_sdk_history.py', 'voice/agentcall_sdk_prompt.py', 'voice/agentcall_recognition_batch.py', 'voice/agentcall_speech_chunk_budget.py', 'voice/agentcall_turn_stream_state.py', 'voice/agentcall_hangup_request.py', 'voice/agentcall_reasoning_mode.py', 'voice/agentcall_recognition_quality.py', 'voice/agentcall_event_subscribers.py', 'voice/agentcall_terminal_effect.py', 'voice/agentcall_vad_detector.py', 'question_call_core.py', 'question_phone_route.py', 'question_terminal_receipt.py', 'voice/agentcall_question_call.py', 'voice/agentcall_question_custody.py', 'question_admission.py', 'question_readback.py', 'voice/agentcall_question_listen.py', 'voice/agentcall_engine_selection.py', 'voice/agentcall_worker_boot_route.py', 'voice/agentcall_secretary_api.py', 'voice/agentcall_secretary_readback.py', 'voice/agentcall_session_policy.py', 'voice/agentcall_control_protocol.py', 'voice/agentcall_llm_http.py', 'voice/agentcall_voice_tls.py', 'voice/agentcall_voice_http.py', 'voice/agentcall_tts_http.py', 'voice/agentcall_stt_http.py', 'voice/agentcall_recognition_state.py', 'voice/agentcall_incoming_media.py', 'voice/agentcall_playback_transport.py',
    'relay_account_bridge.py', 'contact_start.py', 'connector_contract.py', 'connector_live_history.py', 'poll_history_storage.py', 'mcp_dispatch.py',
    'matrix_calls.py', 'noticeplace_calls.py', 'telegram_calls.py', 'telegram_call_relay.py', 'telemost/meetings.py', 'static/telemost.html', 'search.py', 'semantic_index.py')) + tuple(
    'connectors/telegram-grammers/' + f for f in ('Cargo.toml', 'Cargo.lock',
        'src/button_prepare.rs', 'src/account_page.rs', 'src/candidate.rs', 'src/contact_resolve.rs', 'src/drafts.rs', 'src/enrollment.rs', 'src/enrollment_http.rs', 'src/handover.rs',
        'src/history_page.rs', 'src/incoming.rs', 'src/key_session.rs', 'src/lib.rs', 'src/lifecycle.rs',
        'src/main.rs', 'src/native_http.rs', 'src/native.rs', 'src/operations.rs', 'src/poll.rs',
        'src/provider.rs', 'src/read_ack.rs', 'src/server.rs', 'src/store.rs', 'src/typing.rs', 'src/verify.rs', 'src/watchdog.rs')) + (
    'deploy/whatsapp-qr-connector/server.mjs',
    'deploy/whatsapp-qr-connector/whatsapp-send-recovery.mjs',
) + BACKEND_NATIVE_CORE_HASH_PATHS + BACKEND_NATIVE_SERVER_HASH_PATHS



# The configured match stage moved to the private read-store crate; only
# recovered immutable source trees may contain this previously hashed path.
BACKEND_RETIRED_NATIVE_CORE_SOURCES = (
    'rust/userio-core/src/configured_auth_match.rs',
)
# Former visitor plan/test paths retain the historical position before inbound.
BACKEND_RETIRED_VISITOR_PLAN_SOURCES = (
    'rust/userio-core/src/anonymous_visitor_plan.rs',
    'rust/userio-core/src/anonymous_visitor_plan_tests.rs',
)
# Keep the former login plan/test paths at their original historical order,
# immediately before draft_formatting, not at the configured matcher anchor.
BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES = (
    'rust/userio-core/src/login_challenge_plan.rs',
    'rust/userio-core/src/login_challenge_plan_tests.rs',
)
# These cfg(test) module paths existed before the current hash manifest
# began covering them. Gate recovery on the new comparator's revision
# marker so old receipts do not acquire extra source keys.
BACKEND_AUTH_TEST_HASH_ADDITIONS = (
    'rust/userio-core/src/restricted_route_policy_tests.rs',
    'rust/userio-core/src/anonymous_visitor_plan_tests.rs',
    'rust/userio-core/src/inbound_auth_contract_tests.rs',
    'rust/userio-core/src/login_challenge_plan_tests.rs',
)
BACKEND_AUTH_COMPARE_MARKER = 'rust/userio-core/src/ascii_compare.rs'
# These files existed on the local search chain before the hash manifest
# began covering them. Exact historical declarations control recovery.
BACKEND_MCP_SEARCH_HASH_ADDITIONS = (
    'rust/userio-core/src/mcp_search_boundary.rs',
    'rust/userio-core/src/mcp_search_boundary_tests.rs',
)
BACKEND_MCP_READ_CATALOG_HASH_ADDITIONS = (
    'rust/userio-core/src/mcp_read_catalog.rs',
    'rust/userio-core/src/mcp_read_catalog_tests.rs',
)

# These sources did not exist in older completed-release receipts. The
# replacement always hashes the entire current manifest; recovery selects
# these additions only when the original immutable Git tree actually has them.
BACKEND_REVISION_ADDED_SOURCES = (
    'rust/userio-read-store/src/configured_telegram_voice_retry.rs',
    'rust/userio-read-store/src/configured_telegram_voice_download.rs',
    'rust/userio-read-store/src/configured_telegram_registry_voice_http.rs',
    'rust/userio-read-store/src/private_path_writer_wal_staged_voice_download_tests.rs',
    'src/universal_userio/account_connections.py',
    'src/universal_userio/sms_ingress.py',
    'rust/userio-core/src/voice_incoming_receive.rs',
    'rust/userio-core/src/voice_incoming_receive_tests.rs',
    'rust/userio-core/src/live_history_header.rs',
    'rust/userio-core/src/live_history_identity_plan.rs',
    'rust/userio-core/src/guarded_delivery_resolution.rs',
    'rust/userio-core/src/search_presentation.rs',
    'rust/userio-core/src/search_hit_projection.rs',
    'rust/userio-core/src/search_hit_composition.rs',
    'rust/userio-core/src/search_normalized_terms.rs',
    'rust/userio-core/src/search_lexical_tail.rs',
    'rust/userio-core/src/search_casefold_table.rs',
    'rust/userio-core/src/search_casefold_table_part1.rs',
    'rust/userio-core/src/search_casefold_table_part2.rs',
    'rust/userio-core/src/search_casefold_table_part3.rs',
    'rust/userio-core/src/search_raw_normalize.rs',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.part2.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/CaseFolding.part3.txt',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/LICENSE',
    'rust/userio-core/tests/fixtures/unicode-15.0.0/PROVENANCE.md',
    'rust/userio-core/src/search_score.rs',
    'rust/userio-core/src/search_fuzzy_rank.rs',
    'rust/userio-core/src/search_fuzzy_coordinator.rs',
    'rust/userio-core/src/search_html_text.rs',
    'rust/userio-core/src/search_html_lexer.rs',
    'rust/userio-core/src/search_provider_link.rs',
    'rust/userio-core-python/src/message_projection.rs',
    'connectors/telegram-grammers/src/button_prepare.rs',
    'connectors/telegram-grammers/src/history_page.rs',
    'connectors/telegram-grammers/src/contact_resolve.rs',
    'connectors/telegram-grammers/src/watchdog.rs',
    'connectors/telegram-grammers/src/typing.rs',
    'connectors/telegram-grammers/src/read_ack.rs',
    'connectors/telegram-grammers/src/poll.rs',
    'rust/userio-core/src/poll_contract.rs',
    'rust/userio-core/src/poll_observation.rs',
    'rust/userio-core/src/attachment_presentation.rs',
    NATIVE_CORE_PACKAGING_MARKER,
    'rust/userio-core/src/archive_wav.rs',
    'rust/userio-core/src/archive_timeline.rs',
    'rust/userio-core/src/connector_capabilities.rs',
    'rust/userio-core/src/connector_person_profile.rs',
    'rust/userio-core/src/contact_projection.rs',
    'rust/userio-core/src/delivery_presentation.rs',
    'rust/userio-core/src/draft_edit_transition.rs',
    'rust/userio-core/src/draft_rejection_transition.rs',
    'rust/userio-core/src/restricted_route_policy.rs',
    'rust/userio-core/src/restricted_route_policy_tests.rs',
    'rust/userio-core/src/mcp_search_boundary.rs',
    'rust/userio-core/src/mcp_search_boundary_tests.rs',
    'rust/userio-core/src/mcp_read_catalog.rs',
    'rust/userio-core/src/mcp_read_catalog_tests.rs',
    'rust/userio-core/src/configured_auth_match.rs',
    'rust/userio-core/src/ascii_compare.rs',
    'rust/userio-core/src/anonymous_visitor_plan.rs',
    'rust/userio-core/src/anonymous_visitor_plan_tests.rs',
    'rust/userio-core/src/inbound_auth_contract.rs',
    'rust/userio-core/src/inbound_auth_contract_tests.rs',
    'rust/userio-core/src/login_challenge_plan.rs',
    'rust/userio-core/src/login_challenge_plan_tests.rs',
    'rust/userio-core/src/draft_formatting.rs',
    'rust/userio-core/src/limits.rs',
    'rust/userio-core/src/mail_display.rs',
    'rust/userio-core/src/scheduling.rs',
    'rust/userio-core/src/semantic_chunk.rs',
    'src/universal_userio/connector_capabilities.py',
    'src/universal_userio/connector_source.py',
    'src/universal_userio/max_ingress.py',
    'src/universal_userio/channels/matrix.py', 'src/universal_userio/matrix_yandex_projection.py',
    'rust/userio-core/src/question_acquire.rs',
    'src/universal_userio/group_create_receipt.py',
    'rust/userio-core/src/group_create_receipt.rs',
    'src/universal_userio/telegram_member_readback.py',
    'rust/userio-core/src/telegram_member_readback.rs',
    'rust/userio-core/src/mcp_compaction.rs',
    'rust/userio-core/src/adapter_read_sdk.rs',
    'rust/userio-core/src/read_startup_paths.rs',
    'rust/userio-core/src/chatgpt_body_projection.rs',
    'rust/userio-core/src/sms_message_projection.rs',
    'rust/userio-core/src/sms_gateway_inbound.rs',
    'rust/userio-core/src/sms_gateway_http_transport.rs',
    'rust/userio-core/src/sms_gateway_timestamp.rs',
    'rust/userio-core/src/dion_history_adapter.rs',
    'rust/userio-core/src/dion_history_connector_v1.rs',
    'rust/userio-core/src/email_read_adapter.rs',
    'rust/userio-core/src/gmail_poll_adapter.rs',
    'rust/userio-core/src/mail_read_sdk_bridge.rs',
    'rust/userio-core/src/matrix_adapter_core.rs',
    'rust/userio-core/src/matrix_bound_gap.rs',
    'rust/userio-core/src/matrix_yandex_adapter_commands.rs',
    'rust/userio-core/src/max_catalog_projection.rs',
    'rust/userio-core/src/native_email_read.rs',
    'rust/userio-core/src/native_himalaya_read.rs',
    'rust/userio-core/src/native_himalaya_sender.rs',
    'rust/userio-core/src/mcp_control.rs',
    'rust/userio-core/src/telegram_sdk_read.rs',
    'rust/userio-core/src/telegram_whatsapp_projection_commands.rs',
    'rust/userio-core/src/telegram_whatsapp_sdk.rs',
    'rust/userio-core/src/telemost_archive_resume.rs',
    'rust/userio-core/src/telemost_watch_tracks.rs',
    'rust/userio-core/src/telemost_stop_receipt.rs',
    'rust/userio-core/src/matrix_inbound_intake.rs',
    'rust/userio-core/src/telegram_terminal_missed.rs',
    'rust/userio-core/src/telegram_worker_lifecycle.rs',
    'rust/userio-core/src/question_phone_dialogue.rs',
    'rust/userio-core/src/matrix_call_lifecycle.rs',
    'rust/userio-core/src/telemost_metadata_adapter.rs',
    'rust/userio-core/src/telemost_metadata_http_bridge.rs',
    'rust/userio-core/src/telemost_metadata_projection.rs',
    'rust/userio-core/src/vk_message_text.rs',
    'rust/userio-core/src/whatsapp_read_adapter.rs',
    'rust/userio-core/src/whatsapp_original_readback.rs',
    'rust/userio-core/src/matrix_original_readback.rs',
    'rust/userio-core/src/yandex_messenger_adapter_core.rs',
    *BACKEND_NATIVE_SERVER_HASH_PATHS,
    'rust/userio-core-python/src/archive_manifest_writer.rs',
    'rust/userio-core-python/src/archive_manifest_writer_binding.rs',
    'rust/userio-core-python/src/archive_manifest_writer_tests.rs',
    'rust/userio-core-python/src/archive_recording_packets.rs',
    'rust/userio-core-python/src/archive_recording_packets_binding.rs',
    'rust/userio-core-python/src/archive_recording_packets_tests.rs',
    'rust/userio-core-python/src/archive_track_fd.rs',
    'rust/userio-core-python/src/archive_track_fd_tests.rs',
    'rust/userio-core-python/src/archive_track_reservation.rs',
    'rust/userio-core-python/src/archive_track_reservation_tests.rs',
    'rust/userio-core-python/src/archive_track_writer.rs',
    'rust/userio-core-python/src/archive_track_writer_tests.rs',
    'rust/userio-core-python/src/voice_gateway_lifecycle_binding.rs',
    'rust/userio-core/src/voice_gateway_lifecycle.rs',
    'rust/userio-core/src/voice_gateway_lifecycle_tests.rs',
    'rust/userio-core-python/src/voice_prepared_registry_binding.rs',
    'rust/userio-core-python/src/voice_speech_pcm_binding.rs',
    'rust/userio-core/src/voice_prepared_registry.rs',
    'rust/userio-core/src/voice_prepared_registry_tests.rs',
    'rust/userio-core/src/voice_speech_pcm.rs',
    'rust/userio-core/src/voice_speech_wav.rs',
    'rust/userio-core/src/voice_speech_wav_tests.rs',
    'rust/userio-core/src/voice_resample.rs',
    'rust/userio-core/src/voice_resample_tests.rs',
    'rust/userio-core/src/voice_fixed_assets.rs',
    'rust/userio-core/src/voice_fixed_assets_tests.rs',
    'rust/userio-core-python/src/voice_fixed_assets_binding.rs',
    'rust/userio-core/src/voice_speech_pcm_tests.rs',
    'rust/userio-core/src/voice_incoming_media.rs',
    'rust/userio-core/src/voice_incoming_media_tests.rs',
    'rust/userio-core/src/voice_playback_packetizer.rs',
    'rust/userio-core/src/voice_playback_packetizer_tests.rs',
    'rust/userio-core/src/voice_wait_manifest.rs',
    'rust/userio-core/src/voice_wait_manifest_tests.rs',
    'rust/userio-core-python/src/voice_incoming_media_binding.rs',
    'rust/userio-core-python/src/voice_playback_packetizer_binding.rs',
    'rust/userio-core/src/voice_recognition_state.rs',
    'rust/userio-core/src/voice_recognition_state_tests.rs',
    'rust/userio-core-python/src/voice_recognition_state_binding.rs',
    'rust/userio-core/src/connected_poll_retry.rs',
    'rust/userio-core/src/voice_control_dispatch.rs',
    'rust/userio-core/src/voice_control_dispatch_tests.rs',
    'rust/userio-core/src/voice_session_policy.rs',
    'rust/userio-core-python/src/voice_recording_close_binding.rs',
    'rust/userio-core-python/src/voice_turn_playback_gate_binding.rs',
    'rust/userio-core/src/voice_recording_close.rs',
    'rust/userio-core/src/voice_transcription_claim.rs',
    'rust/userio-core/src/voice_turn_playback_gate.rs',
    'rust/userio-core-python/src/voice_transcription_chunk_binding.rs',
    'rust/userio-core-python/src/voice_transcription_segments_binding.rs',
    'rust/userio-core/src/voice_transcription_chunk.rs',
    'rust/userio-core/src/voice_transcription_segments.rs',
    'rust/userio-core-python/src/telegram_connector_rpc_binding.rs',
    'rust/userio-core/src/telegram_passive_projection.rs',
    'rust/userio-core/src/telegram_passive_projection_tests.rs',
    'rust/userio-core-python/src/voice_sdk_turn_lifecycle_binding.rs',
    'rust/userio-core/src/voice_command_queue.rs',
    'rust/userio-core/src/voice_sdk_turn_lifecycle.rs',
    'rust/userio-core-python/src/voice_sdk_prompt_binding.rs',
    'rust/userio-core/src/voice_phrase_boundary.rs',
    'rust/userio-core/src/voice_sdk_prompt.rs',
    'rust/userio-core-python/src/voice_recognition_batch_binding.rs',
    'rust/userio-core-python/src/voice_speech_chunk_budget_binding.rs',
    'rust/userio-core-python/src/voice_turn_stream_state_binding.rs',
    'rust/userio-core/src/auto_reply_keyword.rs',
    'rust/userio-core/src/voice_recognition_batch.rs',
    'rust/userio-core/src/voice_speech_chunk_budget.rs',
    'rust/userio-core/src/voice_turn_stream_state.rs',
    'rust/userio-core-python/src/voice_hangup_request_binding.rs',
    'rust/userio-core-python/src/voice_reasoning_mode_binding.rs',
    'rust/userio-core-python/src/voice_recognition_quality_binding.rs',
    'rust/userio-core/src/voice_hangup_request.rs',
    'rust/userio-core/src/voice_reasoning_mode.rs',
    'rust/userio-core/src/voice_recognition_quality.rs',
    'rust/userio-core-python/src/voice_event_subscribers_binding.rs',
    'rust/userio-core-python/src/voice_terminal_plan_binding.rs',
    'rust/userio-core-python/src/voice_vad_detector_binding.rs',
    'rust/userio-core/src/voice_event_subscribers.rs',
    'rust/userio-core/src/voice_terminal_plan.rs',
    'rust/userio-core/src/voice_vad_detector.rs',
    'rust/userio-core-python/src/voice_question_custody_binding.rs',
    'rust/userio-core-python/src/voice_question_receipt_binding.rs',
    'rust/userio-core/src/voice_question_custody.rs',
    'rust/userio-core/src/voice_question_receipt.rs',
    'rust/userio-core-python/src/voice_question_admission_binding.rs',
    'rust/userio-core-python/src/voice_question_readback_binding.rs',
    'rust/userio-core-python/src/voice_question_utterance_binding.rs',
    'rust/userio-core/src/voice_question_admission.rs',
    'rust/userio-core/src/voice_question_readback.rs',
    'rust/userio-core/src/voice_question_utterance.rs',
    'rust/userio-core-python/src/voice_engine_plan_binding.rs',
    'rust/userio-core-python/src/voice_worker_boot_route_binding.rs',
    'rust/userio-core/src/voice_engine_plan.rs',
    'rust/userio-core/src/voice_worker_boot_route.rs',
    'rust/userio-core-python/src/voice_secretary_call_readback_binding.rs',
    'rust/userio-core/src/voice_secretary_call_readback.rs',
)
# These existing sources become mandatory provenance checks only in the
# immutable revisions that introduce their corresponding native capabilities.
BACKEND_EXISTING_HASH_GATES = {
    'src/universal_userio/connector_contract.py': 'connectors/telegram-grammers/src/contact_resolve.rs',
    'src/universal_userio/connector_live_history.py': 'connectors/telegram-grammers/src/history_page.rs',
    'src/universal_userio/poll_history_storage.py': 'src/universal_userio/poll_history_storage.py',
    'src/universal_userio/account_operations.py': 'rust/userio-core/src/draft_formatting.rs',
    'src/universal_userio/draft_formatting.py': 'rust/userio-core/src/draft_formatting.rs',
    'src/universal_userio/delivery_receipt.py': 'rust/userio-core/src/delivery_presentation.rs',
    'src/universal_userio/question_coordination.py': 'rust/userio-core/src/question_acquire.rs',
    'src/universal_userio/question_runtime.py': 'rust/userio-core/src/question_acquire.rs',
    'src/universal_userio/channels/gmail.py': 'rust/userio-core/src/mail_display.rs',
    'src/universal_userio/gmail_ingress.py': 'rust/userio-core/src/mail_display.rs',
    'src/universal_userio/search.py': 'rust/userio-core/tests/fixtures/search_fts_terms_v1.json',
    'src/universal_userio/semantic_index.py': 'rust/userio-core/src/semantic_chunk.rs',
    **{p: NATIVE_CORE_PACKAGING_MARKER for p in (*BACKEND_NATIVE_CORE_HASH_PATHS, *BACKEND_RETIRED_NATIVE_CORE_SOURCES, *BACKEND_RETIRED_VISITOR_PLAN_SOURCES, *BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES) if p != NATIVE_CORE_PACKAGING_MARKER},
    **{p: BACKEND_AUTH_COMPARE_MARKER for p in BACKEND_AUTH_TEST_HASH_ADDITIONS},
    **{p: NATIVE_SERVER_PACKAGING_MARKER for p in BACKEND_NATIVE_SERVER_HASH_PATHS
       if p != NATIVE_SERVER_PACKAGING_MARKER},
    **{p: NATIVE_READ_STORE_MARKER for p in BACKEND_NATIVE_READ_STORE_HASH_PATHS},
    **{p: SMS_NATIVE_PROVIDER_MARKER for p in BACKEND_NATIVE_PROVIDER_HTTP_HASH_PATHS},
    **{p: NATIVE_YANDEX_FACTORY_MARKER for p in BACKEND_NATIVE_YANDEX_HASH_PATHS},
    **{p: NATIVE_MAX_FACTORY_MARKER for p in BACKEND_NATIVE_MAX_HASH_PATHS},
    'src/universal_userio/channels/vk_personal.py': 'rust/userio-provider-http/src/vk_history.rs',
    'src/universal_userio/voice/agentcall_recording.py': 'rust/userio-core-python/src/archive_track_writer.rs',
    'src/universal_userio/voice/agentcall_incoming_protocol.py': 'src/universal_userio/voice/agentcall_incoming_protocol.py',
    'src/universal_userio/voice/agentcall_realtime_bridge.py': 'src/universal_userio/voice/agentcall_incoming_protocol.py',
    'src/universal_userio/voice/agentcall_gateway_lifecycle.py': 'src/universal_userio/voice/agentcall_gateway_lifecycle.py',
    'src/universal_userio/voice/agentcall_prepared_registry.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
    'src/universal_userio/matrix_call_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
    'src/universal_userio/telegram_call_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
    'src/universal_userio/voice/matrix_call_answer_worker.py': 'src/universal_userio/voice/agentcall_prepared_registry.py',
    'src/universal_userio/voice/agentcall_speech_pcm.py': 'src/universal_userio/voice/agentcall_speech_pcm.py',
    'src/universal_userio/voice/agentcall_dot.py': 'rust/userio-core/src/voice_resample.rs',
    'src/universal_userio/voice/agentcall_fixed_assets.py': 'src/universal_userio/voice/agentcall_fixed_assets.py',
    'src/universal_userio/voice/agentcall_recording_close.py': 'src/universal_userio/voice/agentcall_recording_close.py',
    'src/universal_userio/voice/agentcall_recording_transcribe.py': 'src/universal_userio/voice/agentcall_recording_transcribe.py',
    'src/universal_userio/voice/agentcall_transcription_claim.py': 'src/universal_userio/voice/agentcall_transcription_claim.py',
    'src/universal_userio/voice/agentcall_turn_playback_gate.py': 'src/universal_userio/voice/agentcall_turn_playback_gate.py',
    'src/universal_userio/voice/agentcall_transcription_chunk.py': 'src/universal_userio/voice/agentcall_transcription_chunk.py',
    'src/universal_userio/voice/agentcall_transcription_publication.py': 'src/universal_userio/voice/agentcall_transcription_publication.py',
    'src/universal_userio/voice/agentcall_transcription_segments.py': 'src/universal_userio/voice/agentcall_transcription_segments.py',
    'src/universal_userio/voice/agentcall_transport_frames.py': 'src/universal_userio/voice/agentcall_transport_frames.py',
    'src/universal_userio/static/index.html': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/landing.html': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/connect-accounts.html': 'rust/userio-read-store/src/native_frontend_routes.rs',
    'src/universal_userio/static/docs.html': 'rust/userio-read-store/src/native_frontend_routes.rs',
    'src/universal_userio/static/connect-mcp.html': 'rust/userio-read-store/src/native_frontend_routes.rs',
    'src/universal_userio/static/connect-phone.html': 'rust/userio-read-store/src/native_frontend_routes.rs',
    'src/universal_userio/static/assets/userio-onboarding.css': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/userio-onboarding-theme.js': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/index-BxuAv54N.js': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/index-DClPV7ZK.css': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/geist-latin-wght-normal-BgDaEnEv.woff2': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/static/assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2': 'rust/userio-read-store/src/native_raw_frontend.rs',
    'src/universal_userio/telegram_connector_rpc.py': 'src/universal_userio/telegram_connector_rpc.py',
    'src/universal_userio/matrix_rtc_crypto.py': 'src/universal_userio/matrix_rtc_crypto.py',
    'src/universal_userio/rust_core_binding.py': 'src/universal_userio/rust_core_binding.py',
    'src/universal_userio/voice/agentcall_command_queue.py': 'src/universal_userio/voice/agentcall_command_queue.py',
    'src/universal_userio/voice/agentcall_fast_agent_worker.py': 'src/universal_userio/voice/agentcall_fast_agent_worker.py',
    'src/universal_userio/voice/agentcall_sdk_turn_lifecycle.py': 'src/universal_userio/voice/agentcall_sdk_turn_lifecycle.py',
    'src/universal_userio/voice/agentcall_voice_access.py': 'src/universal_userio/voice/agentcall_voice_access.py',
    'src/universal_userio/voice/agentcall_phrase_boundary.py': 'src/universal_userio/voice/agentcall_phrase_boundary.py',
    'src/universal_userio/voice/agentcall_sdk_history.py': 'src/universal_userio/voice/agentcall_sdk_history.py',
    'src/universal_userio/voice/agentcall_sdk_prompt.py': 'src/universal_userio/voice/agentcall_sdk_prompt.py',
    'src/universal_userio/voice/agentcall_recognition_batch.py': 'src/universal_userio/voice/agentcall_recognition_batch.py',
    'src/universal_userio/voice/agentcall_speech_chunk_budget.py': 'src/universal_userio/voice/agentcall_speech_chunk_budget.py',
    'src/universal_userio/voice/agentcall_turn_stream_state.py': 'src/universal_userio/voice/agentcall_turn_stream_state.py',
    'src/universal_userio/voice/agentcall_hangup_request.py': 'src/universal_userio/voice/agentcall_hangup_request.py',
    'src/universal_userio/voice/agentcall_reasoning_mode.py': 'src/universal_userio/voice/agentcall_reasoning_mode.py',
    'src/universal_userio/voice/agentcall_recognition_quality.py': 'src/universal_userio/voice/agentcall_recognition_quality.py',
    'src/universal_userio/voice/agentcall_event_subscribers.py': 'src/universal_userio/voice/agentcall_event_subscribers.py',
    'src/universal_userio/voice/agentcall_terminal_effect.py': 'src/universal_userio/voice/agentcall_terminal_effect.py',
    'src/universal_userio/voice/agentcall_vad_detector.py': 'src/universal_userio/voice/agentcall_vad_detector.py',
    'src/universal_userio/question_call_core.py': 'src/universal_userio/question_call_core.py',
    'src/universal_userio/question_phone_route.py': 'src/universal_userio/question_phone_route.py',
    'src/universal_userio/question_terminal_receipt.py': 'src/universal_userio/question_terminal_receipt.py',
    'src/universal_userio/voice/agentcall_question_call.py': 'src/universal_userio/voice/agentcall_question_call.py',
    'src/universal_userio/voice/agentcall_question_custody.py': 'src/universal_userio/voice/agentcall_question_custody.py',
    'src/universal_userio/question_admission.py': 'src/universal_userio/question_admission.py',
    'src/universal_userio/question_readback.py': 'src/universal_userio/question_readback.py',
    'src/universal_userio/voice/agentcall_question_listen.py': 'src/universal_userio/voice/agentcall_question_listen.py',
    'src/universal_userio/voice/agentcall_engine_selection.py': 'src/universal_userio/voice/agentcall_engine_selection.py',
    'src/universal_userio/voice/agentcall_worker_boot_route.py': 'src/universal_userio/voice/agentcall_worker_boot_route.py',
    'src/universal_userio/voice/agentcall_secretary_api.py': 'src/universal_userio/voice/agentcall_secretary_api.py',
    'src/universal_userio/voice/agentcall_secretary_readback.py': 'src/universal_userio/voice/agentcall_secretary_readback.py',
    'src/universal_userio/voice/agentcall_session_policy.py': 'src/universal_userio/voice/agentcall_session_policy.py',
    'src/universal_userio/voice/agentcall_control_protocol.py': 'src/universal_userio/voice/agentcall_control_protocol.py',
    'src/universal_userio/voice/agentcall_llm_http.py': 'src/universal_userio/voice/agentcall_llm_http.py',
    'src/universal_userio/voice/agentcall_voice_tls.py': 'src/universal_userio/voice/agentcall_voice_tls.py',
    'src/universal_userio/voice/agentcall_voice_http.py': 'src/universal_userio/voice/agentcall_voice_http.py',
    'src/universal_userio/voice/agentcall_tts_http.py': 'src/universal_userio/voice/agentcall_tts_http.py',
    'src/universal_userio/voice/agentcall_stt_http.py': 'src/universal_userio/voice/agentcall_stt_http.py',
    'src/universal_userio/voice/agentcall_recognition_state.py': 'src/universal_userio/voice/agentcall_recognition_state.py',
    'src/universal_userio/voice/agentcall_incoming_media.py': 'src/universal_userio/voice/agentcall_incoming_media.py',
    'src/universal_userio/voice/agentcall_playback_transport.py': 'src/universal_userio/voice/agentcall_playback_transport.py',
}


def _historical_manifest_tree(revision):
    # Parse only immutable historical source; never execute the release script
    # or derive expected source membership from the receipt being checked.
    return ast.parse(output(repo_git_argv(
        ROOT, 'show', f'{revision}:scripts/container_release.py')))


def _historical_manifest_assignment(tree, name):
    assignments = [node for node in tree.body if isinstance(node, ast.Assign)
                   and any(isinstance(target, ast.Name) and target.id == name
                           for target in node.targets)]
    if len(assignments) != 1:
        raise RuntimeError('invalid historical backend source manifest')
    return assignments[0].value


def _historical_button_prepare_hash_path(tree):
    """The file existed before the release manifest actually hashed it.

    An unknown declaration shape refuses recovery rather than silently dropping
    a hash.
    """
    sources = _historical_manifest_assignment(tree, 'BACKEND_SOURCE_HASH_PATHS')
    connector_blocks = [
        node for node in ast.walk(sources)
        if isinstance(node, ast.GeneratorExp)
        and isinstance(node.elt, ast.BinOp)
        and isinstance(node.elt.op, ast.Add)
        and isinstance(node.elt.left, ast.Constant)
        and node.elt.left.value == 'connectors/telegram-grammers/'
    ]
    if len(connector_blocks) != 1 or len(connector_blocks[0].generators) != 1:
        raise RuntimeError('unknown historical connector source manifest')
    block = connector_blocks[0]
    generator = block.generators[0]
    items = generator.iter
    if (not isinstance(block.elt.right, ast.Name)
            or not isinstance(generator.target, ast.Name)
            or block.elt.right.id != generator.target.id
            or generator.ifs or generator.is_async
            or not isinstance(items, ast.Tuple) or not all(
                isinstance(item, ast.Constant) and isinstance(item.value, str) for item in items.elts)):
        raise RuntimeError('unknown historical connector source manifest')
    return any(item.value == 'src/button_prepare.rs' for item in items.elts)


def _historical_native_hash_path(tree, path):
    # Source presence does not establish historical manifest membership.
    # Preserve the exact old immutable declaration, never receipt assertions.
    items = _historical_manifest_assignment(tree, 'BACKEND_NATIVE_CORE_HASH_PATHS')
    if not isinstance(items, ast.Tuple) or not all(
            isinstance(item, ast.Constant) and isinstance(item.value, str)
            or isinstance(item, ast.Name) and item.id == 'NATIVE_CORE_PACKAGING_MARKER'
            for item in items.elts):
        raise RuntimeError('unknown historical native source manifest')
    return any(isinstance(item, ast.Constant) and item.value == path for item in items.elts)


def backend_recovery_hash_paths(revision, recorded_hashes):
    sources = BACKEND_SOURCE_HASH_PATHS
    if '/opt/userio-telegram-qr/server.mjs' in recorded_hashes:
        return tuple(p for p in sources if not p.startswith('connectors/telegram-grammers/')
                     and p not in BACKEND_EXISTING_HASH_GATES
                     and p not in (NATIVE_CORE_PACKAGING_MARKER, NATIVE_SERVER_PACKAGING_MARKER)) + tuple(
            'deploy/telegram-qr-connector/' + f for f in ('server.mjs', 'account-card.mjs', 'session-lock.mjs'))
    # Keep historical configured matcher ordering as well as exact membership.
    compare_index = sources.index(BACKEND_AUTH_COMPARE_MARKER)
    sources = (sources[:compare_index] + BACKEND_RETIRED_NATIVE_CORE_SOURCES
               + sources[compare_index:])
    visitor_index = sources.index('rust/userio-core/src/inbound_auth_contract.rs')
    sources = (sources[:visitor_index] + BACKEND_RETIRED_VISITOR_PLAN_SOURCES
               + sources[visitor_index:])
    login_index = sources.index('rust/userio-core/src/draft_formatting.rs')
    sources = (sources[:login_index] + BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES
               + sources[login_index:])
    additions = set(BACKEND_REVISION_ADDED_SOURCES)
    # A pre-existing runtime source may be gated by a new versioned fixture;
    # markers select a revision but are not added to the deployed hash list.
    markers = tuple(dict.fromkeys((*BACKEND_REVISION_ADDED_SOURCES, *BACKEND_EXISTING_HASH_GATES.values())))
    present = set(output(repo_git_argv(ROOT, 'ls-tree', '-r', '--name-only', revision, '--',
                                      *markers)).splitlines())
    if not present <= set(markers):
        raise RuntimeError('invalid revision source-tree selection')
    button = 'connectors/telegram-grammers/src/button_prepare.rs'
    login_test = 'rust/userio-core/src/login_challenge_plan_tests.rs'
    check_login = login_test in present and BACKEND_AUTH_COMPARE_MARKER in present
    check_mcp = set((*BACKEND_MCP_SEARCH_HASH_ADDITIONS,
                     *BACKEND_MCP_READ_CATALOG_HASH_ADDITIONS)) & present
    if button in present or check_login or check_mcp:
        historical = _historical_manifest_tree(revision)
        if button in present and not _historical_button_prepare_hash_path(historical):
            present.remove(button)
        if check_login and not _historical_native_hash_path(historical, login_test):
            present.remove(login_test)
        for path in check_mcp:
            if not _historical_native_hash_path(historical, path):
                present.remove(path)
    return tuple(path for path in sources
                 if (path not in additions or path in present)
                 and (path not in BACKEND_EXISTING_HASH_GATES
                      or BACKEND_EXISTING_HASH_GATES[path] in present))


def backend_source_target(path: str) -> str:
    if path == NATIVE_CORE_PACKAGING_MARKER:
        return '/opt/universal-userio/native-core-source/check_userio_core.py'
    if path == NATIVE_SERVER_PACKAGING_MARKER:
        return '/opt/universal-userio/native-core-source/check_userio_native_server.py'
    if path in BACKEND_NATIVE_SERVER_HASH_PATHS and path.startswith('rust/'):
        return '/opt/universal-userio/native-core-source/' + path
    if path in (*BACKEND_NATIVE_CORE_HASH_PATHS, *BACKEND_RETIRED_NATIVE_CORE_SOURCES, *BACKEND_RETIRED_VISITOR_PLAN_SOURCES, *BACKEND_RETIRED_LOGIN_CHALLENGE_SOURCES) and path.startswith('rust/'):
        return '/opt/universal-userio/native-core-source/' + path
    if path.startswith('connectors/telegram-grammers/'):
        return '/opt/userio-telegram-grammers/' + path.removeprefix('connectors/telegram-grammers/')
    if path.startswith('src/universal_userio/'):
        return '/opt/universal-userio/' + path
    if path.startswith('deploy/telegram-qr-connector/'):
        return '/opt/userio-telegram-qr/' + path.rsplit('/', 1)[1]
    if path.startswith('deploy/whatsapp-qr-connector/'):
        return '/opt/userio-whatsapp-qr/' + path.rsplit('/', 1)[1]
    raise ValueError('unrecognized backend source path')

def _verify_telegram_candidate(candidate):
    if candidate.get('rust_executable') is not True or candidate.get('legacy_telegram') is not False:
        raise RuntimeError('candidate does not contain the Rust-only Telegram runtime')

def _verify_telegram_processes(processes):
    if any(p.get('name') == 'telegram' and p.get('command') != ['/usr/local/bin/userio-telegram-grammers'] for p in processes):
        raise RuntimeError('legacy Telegram process configuration is not supported')

def _verify_reaction_journal(directory, uid):
    directory = Path(directory)
    try:
        info = directory.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != uid or stat.S_IMODE(info.st_mode) != 0o700:
            raise ValueError()
        claim = directory / 'reaction-claims.sqlite'
        try:
            info = claim.lstat()
        except FileNotFoundError:
            return
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_uid != uid or stat.S_IMODE(info.st_mode) != 0o600:
            raise ValueError()
    except (OSError, ValueError):
        raise RuntimeError('Telegram journal path is unavailable or has unsafe ownership or permissions') from None


def install_platform_helper():
    if PLATFORM_DROPIN.exists():
        raise RuntimeError('platform helper already installed; reconcile before cutover')
    payload = subprocess.check_output(repo_git_argv(ROOT, 'show',
        'HEAD:src/universal_userio/container_platform.py'))
    helper = Path('/usr/local/lib/userio-container-platform.py')
    if helper.exists():
        raise RuntimeError('unexpected existing platform helper')
    helper.write_bytes(payload); helper.chmod(0o755)
    PLATFORM_DROPIN.parent.mkdir(exist_ok=True)
    PLATFORM_DROPIN.write_text('[Unit]\nDescription=UserIO phone lease adapter (one request, no daemon)\n'
        'ConditionPathExists=/opt/universal-userio/.userio-containerized\n'
        '[Service]\nType=oneshot\nExecStart=\n'
        'ExecStart=/usr/bin/python3 /usr/local/lib/userio-container-platform.py native-lease\n'
        'Restart=no\nTimeoutStartSec=10\nMemoryHigh=128M\nMemoryMax=128M\n'
        'MemorySwapMax=0\nCPUQuota=100%\nTasksMax=32\n')
    command(['systemctl', 'daemon-reload'])


def command(argv, **kwargs):
    return subprocess.run([str(v) for v in argv], check=True, **kwargs)


def output(argv) -> str:
    return command(argv, capture_output=True, text=True).stdout.strip()


def repo_git_argv(repository: Path, *arguments: str) -> list[str]:
    """Run immutable Git reads as the installed owner, never as privileged root.

    Docker, locks and receipts still use root. Do not weaken Git trust, change
    repository ownership, or permit Git modifications in this preflight.
    """
    if not arguments or arguments[0] not in {
        'rev-parse', 'cat-file', 'merge-base', 'show', 'archive', 'ls-tree',
    }:
        raise ValueError('only read-only Git source preflight is permitted')
    repo = Path(repository).resolve(strict=True)
    argv = ['git', '-C', str(repo), *arguments]
    if os.geteuid() != 0:
        return argv
    # ssh_args already uses this documented owner executor for SSH reads.
    owner = pwd.getpwnam('roomhacker')
    if repo.stat().st_uid != owner.pw_uid or (repo / '.git').stat().st_uid != owner.pw_uid:
        raise RuntimeError('repository owner differs from supported Git executor')
    return ['runuser', '-u', 'roomhacker', '--', *argv]


def ssh_args(remote_command):
    args = ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=5', REMOTE, remote_command]
    return ['runuser', '-u', 'roomhacker', '--', *args] if os.getuid() == 0 else args


def private_json(path: Path, value):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(path, os.O_CREAT | os.O_TRUNC | os.O_WRONLY, 0o600)
    with os.fdopen(fd, 'w') as stream:
        json.dump(value, stream, ensure_ascii=False, indent=2)


def proc_environment(pid: int) -> dict[str, str]:
    env = dict(row.decode().split('=', 1) for row in Path(f'/proc/{pid}/environ').read_bytes().split(b'\0') if b'=' in row)
    # systemd's credential mount goes away when its old unit stops. Resolve the
    # same already-installed credentials locally, without printing any value.
    directory = env.pop('CREDENTIALS_DIRECTORY', '')
    if directory:
        for path in Path(directory).iterdir():
            if path.is_file():
                for row in path.read_text().splitlines():
                    key, sep, value = row.partition('=')
                    if sep and key and not key.startswith('#'):
                        env.setdefault(key.strip(), value.strip().strip('"').strip("'"))
    for key in list(env):
        if key.startswith(('INVOCATION_', 'JOURNAL_', 'WATCHDOG_', 'NOTIFY_', 'SYSTEMD_')):
            del env[key]
    env.update(PATH='/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', PYTHONUNBUFFERED='1')
    for key in ('OPENBLAS_NUM_THREADS', 'OMP_NUM_THREADS', 'MKL_NUM_THREADS'):
        env.setdefault(key, '1')
    return env


def database_identity():
    db = sqlite3.connect('file:/var/lib/universal-userio/userio.sqlite3?mode=ro', uri=True)
    try:
        result = {}
        for table in ('users', 'accounts', 'drafts', 'messages', 'messenger_actions'):
            columns = {r[1] for r in db.execute(f'PRAGMA table_info({table})')}
            if not columns:
                continue
            result[table] = {'count': db.execute(f'SELECT COUNT(*) FROM {table}').fetchone()[0]}
            if 'status' in columns:
                result[table]['states'] = dict(db.execute(f'SELECT status,COUNT(*) FROM {table} GROUP BY status'))
        return result
    finally:
        db.close()


def prepare():
    if os.getuid() != 0:
        raise RuntimeError('prepare requires root to preserve installed credentials')
    if (CONFIG / 'baseline.json').exists():
        raise RuntimeError('prepared migration already exists; reuse it instead of replacing the baseline')
    CONFIG.mkdir(mode=0o700, exist_ok=True)
    CONFIG.chmod(0o700)
    processes, units, mounts = [], [], set()
    for unit, (name, argv) in WORKERS.items():
        values = dict(r.split('=', 1) for r in output(['systemctl', 'show', unit, '-pMainPID', '-pUser', '-pActiveState', '-pWorkingDirectory']).splitlines())
        if unit == 'userio-sip-provision.service' and Path('/etc/asterisk/userio-peers').is_dir():
            processes.append(dict(name=name, command=argv, environment={'HOME': '/root'}, cwd='/opt/universal-userio', uid=0, gid=0))
            continue
        if values['ActiveState'] != 'active' or not int(values['MainPID']):
            continue
        if name == 'telegram':
            raise RuntimeError('Telegram Rust account readiness and configuration must be provisioned before migration')
        pid = int(values['MainPID'])
        env = proc_environment(pid)
        uid = int(Path(f'/proc/{pid}/status').read_text().split('Uid:')[1].split()[0])
        gid = int(Path(f'/proc/{pid}/status').read_text().split('Gid:')[1].split()[0])
        groups = list(map(int, Path(f'/proc/{pid}/status').read_text().split('Groups:')[1].splitlines()[0].split()))
        cwd = values['WorkingDirectory']
        if name == 'secretary':
            cwd = '/var/lib/hermes-userio-dispatcher'
            env['PYTHONPATH'] = '/opt/universal-userio/src'
        if name == 'core':
            env.update(USERIO_TELEMOST_LOCAL='1', USERIO_TELEMOST_ROOT='/var/lib/universal-userio/telemost-worker')
        for key, value in env.items():
            if value.startswith('/') and Path(value).is_file() and ('FILE' in key or 'CONFIG' in key):
                mounts.add(value)
        processes.append(dict(name=name, command=argv, environment=env, cwd=cwd, uid=uid, gid=gid, groups=groups))
        units.append(unit)
    if not any(p['name'] == 'core' for p in processes):
        raise RuntimeError('the existing core must be running during preparation')
    rtc_active = output(ssh_args('systemctl --user is-active userio-telemost.service')) == 'active'
    if rtc_active:
        processes.append(dict(name='telemost', command=['python', '-m', 'universal_userio.telemost.worker'],
            uid=1000, gid=1000, cwd='/opt/universal-userio', environment={
                'HOME': '/home/roomhacker', 'USERIO_TELEMOST_ROOT': '/var/lib/universal-userio/telemost-worker',
                'OPENBLAS_NUM_THREADS': '1', 'OMP_NUM_THREADS': '1'}))
    for spec in processes:
        spec['environment'].setdefault('PATH', '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin')
        for key in ('OPENBLAS_NUM_THREADS', 'OMP_NUM_THREADS', 'MKL_NUM_THREADS'):
            spec['environment'].setdefault(key, '1')
    private_json(CONFIG / 'processes.json', {'ready_url': 'http://127.0.0.1:18093/v1/accounts', 'processes': processes})
    for path in ('/home/roomhacker/.config/himalaya', '/home/roomhacker/.ssh', '/root/.ssh',
                 '/home/roomhacker/.hermes/scripts/himalaya-gmail-password',
                 '/home/roomhacker/.hermes/scripts/himalaya-careviolan-gmail-password',
                 '/home/roomhacker/.hermes/secrets/himalaya-careviolan-gmail-app-password',
                 '/home/roomhacker/.hermes/secrets/himalaya-yandex-app-password',
                 '/home/roomhacker/.hermes/secrets/universal-userio-gmail',
                 '/home/roomhacker/agents-projects/hermes-config/runtime/.env'):
        if Path(path).exists():
            mounts.add(path)
    # Keep mount credentials out of public compose. Only paths, never values,
    # are written to this root-only installation override.
    override = {'services': {'backend': {'volumes': [f'{p}:{p}:ro' for p in sorted(mounts)]}}}
    private_json(CONFIG / 'compose.host.json', override)
    baseline = dict(units=units, rtc_active=rtc_active, database=database_identity(),
                    enabled={u: output(['systemctl', 'show', u, '-pUnitFileState', '--value']) for u in units},
                    prepared_at=time.time())
    private_json(CONFIG / 'baseline.json', baseline)
    print(json.dumps({'prepared': True, 'processes': [p['name'] for p in processes], 'connections_preserved': True}))


def prepare_voice():
    """Extend an existing sealed preparation; never replace its baseline."""
    baseline = json.loads((CONFIG / 'baseline.json').read_text())
    if 'voice_units' in baseline:
        raise RuntimeError('voice preparation already exists; reuse it')
    config = json.loads((CONFIG / 'processes.json').read_text())
    processes = [p for p in config['processes'] if p['name'] == 'telemost']
    mounts = {'/opt/noticeplace', '/opt/exmanager-voice/b57ae06', '/run/noticeplace-mesh',
              '/home/roomhacker/.ssh', '/root/.ssh'}
    units = []
    for unit, (name, argv) in VOICE.items():
        pid = int(output(['systemctl', 'show', unit, '-pMainPID', '--value']))
        if not pid:
            raise RuntimeError('required installed voice process is not running: ' + unit)
        env = proc_environment(pid)
        if name == 'gateway':
            env['AGENTCALL_FAST_AGENT_PYTHON'] = '/opt/voice-legacy-sdk/bin/python'
        status = Path(f'/proc/{pid}/status').read_text()
        spec = dict(name=name, command=argv, environment=env, cwd='/opt/universal-userio',
            uid=int(status.split('Uid:')[1].split()[0]), gid=int(status.split('Gid:')[1].split()[0]),
            groups=list(map(int, status.split('Groups:')[1].splitlines()[0].split())))
        processes.append(spec); units.append(unit)
        mounts.update(v for k, v in env.items() if v.startswith('/') and Path(v).is_file()
                      and any(part in k for part in ('FILE', 'CONFIG', 'IDENTITIES', 'MAP')))
    # Protected SDK settings reference separate protected key files. Preserve
    # those paths without serializing their values into images or Git.
    pending = [Path('/etc/agentcall-secretary-voice.json')]
    seen = set()
    while pending:
        path = pending.pop()
        if not path.is_file() or str(path) in seen:
            continue
        seen.add(str(path))
        mounts.add(str(path))
        if path.suffix == '.json':
            data = json.loads(path.read_text())
            def paths(value):
                if isinstance(value, dict):
                    for v in value.values(): yield from paths(v)
                elif isinstance(value, list):
                    for v in value: yield from paths(v)
                elif isinstance(value, str) and value.startswith('/'):
                    yield Path(value)
            pending.extend(paths(data))
    config['processes'] = [p for p in config['processes'] if p['name'] != 'telemost']
    gateway_env = next(p['environment'] for p in processes if p['name'] == 'gateway')
    processes.append(dict(name='transcriptions', command=['python', '-m',
        'universal_userio.container_platform', 'transcriptions'], environment=gateway_env,
        cwd='/opt/universal-userio', uid=0, gid=0))
    private_json(CONFIG / 'processes.json', config)
    private_json(CONFIG / 'voice.json', dict(primary='tts', ready_url='http://127.0.0.1:30802/health',
        health_urls=['http://127.0.0.1:30802/health', 'http://192.168.2.100:19092/v1/calls/health'],
        health_sockets=['/run/agentcall/gatewayd.sock', '/run/agentcall/control.sock',
                        '/var/lib/universal-userio/telemost-worker/worker.sock'], processes=processes))
    override = json.loads((CONFIG / 'compose.host.json').read_text())
    override['services']['voice'] = {'volumes': [f'{p}:{p}:ro' for p in sorted(mounts) if Path(p).exists()]}
    private_json(CONFIG / 'compose.host.json', override)
    baseline['voice_units'] = units
    baseline['inactive_enabled'] = {'userio-sip-provision.service':
        output(['systemctl', 'show', 'userio-sip-provision.service', '-pUnitFileState', '--value'])}
    baseline['voice_enabled'] = {u: output(['systemctl', 'show', u, '-pUnitFileState', '--value']) for u in units}
    # The former Windows Qwen forwarder is not a UserIO dependency anymore:
    # active voice configs use local30802, and current source has no18018 URL.
    baseline['retired_units'] = ['agentcall-tts-tunnel.service']
    baseline['retired_enabled'] = {u: output(['systemctl', 'show', u, '-pUnitFileState', '--value'])
                                  for u in baseline['retired_units']}
    private_json(CONFIG / 'baseline.json', baseline)
    print(json.dumps({'roles': ['backend', 'frontend', 'voice'], 'voice_processes': [p['name'] for p in processes]}))


def assert_idle():
    for target, expected_hostname in ASTERISK_HOSTS:
        remote = (
            "set -eu; step=host_identity; trap 'printf \"USERIO_IDLE_GUARD:%s\\n\" \"$step\" >&2' EXIT; hostname -s; "
            "step=native_asterisk; if command -v asterisk >/dev/null 2>&1; then "
            "sudo -n asterisk -rx 'core show channels count'; "
            "else "
            "step=host_processes; [ \"$(systemctl is-active asterisk.service || true)\" = inactive ]; "
            "host_processes=$(sudo -n ps -e -o comm=); [ -n \"$host_processes\" ]; "
            "if printf '%s\\n' \"$host_processes\" | grep -Eiq '^[[:space:]]*asterisk([[:space:]]|$)'; then exit 1; fi; "
            "check_ss() { printf '%s\\n' \"$1\" | python3 -c 'import sys,ipaddress,re\n"
            "try:\n"
            " lines=sys.stdin.read().splitlines()\n"
            " if not lines or lines[0].split()!=[\"Netid\",\"State\",\"Recv-Q\",\"Send-Q\",\"Local\",\"Address:Port\",\"Peer\",\"Address:Port\"]: raise ValueError()\n"
            " for line in lines[1:]:\n"
            "  p=line.split()\n"
            "  if len(p)!=6 or (p[0],p[1]) not in {(\"tcp\",\"LISTEN\"),(\"udp\",\"UNCONN\")} or not p[2].isascii() or not p[2].isdigit() or not p[3].isascii() or not p[3].isdigit(): raise ValueError()\n"
            "  for i,endpoint in enumerate(p[4:]):\n"
            "   host,port=endpoint.rsplit(\":\",1)\n"
            "   if not (port==\"*\" or (port.isascii() and port.isdigit() and 0<=int(port)<=65535)): raise ValueError()\n"
            "   if not i and port==\"*\": raise ValueError()\n"
            "   if not i and int(port) in {5038,5060,5061}: sys.exit(42)\n"
            "   m=re.fullmatch(r\"\\[([^\\[\\]]+)\\](?:%([A-Za-z0-9_.-]+))?\",host)\n"
            "   if m:\n"
            "    inner=m.group(1); parts=inner.split(\"%\"); zone=m.group(2)\n"
            "    if len(parts)>2 or (len(parts)==2 and (zone or not re.fullmatch(r\"[A-Za-z0-9_.-]+\",parts[1]))): raise ValueError()\n"
            "    if ipaddress.ip_address(parts[0]).version!=6: raise ValueError()\n"
            "   elif host!=\"*\":\n"
            "    parts=host.split(\"%\")\n"
            "    if len(parts)>2 or (len(parts)==2 and not re.fullmatch(r\"[A-Za-z0-9_.-]+\",parts[1])): raise ValueError()\n"
            "    ipaddress.ip_address(parts[0])\n"
            "except (ValueError,TypeError): sys.exit(1)\n' ; }; "
            "step=container_inventory; raw=$(sudo -n docker ps -q); containers=$(printf '%s\\n' \"$raw\" | sort); "
            "step=host_listeners; listeners=$(sudo -n ss -lntu); check_ss \"$listeners\"; "
            "for id in $containers; do "
            "step=container_identity; "
            "full=$(sudo -n docker inspect --format '{{.Id}}' \"$id\"); "
            "printf '%s\\n' \"$full\" | grep -Eq '^[0-9a-f]{64}$' || exit 1; "
            "pid=$(sudo -n docker inspect --format '{{.State.Pid}}' \"$id\"); "
            "case $pid in ''|*[!0-9]*|0) exit 1;; esac; "
            "check_top() { printf '%s\\n' \"$1\" | awk 'NR==1 {if (NF!=2 || $1!=\"PID\" || $2!=\"COMMAND\") exit 1; next} NF<2 || $1 !~ /^[0-9]+$/ || $1==0 || seen[$1]++ {exit 1} {pid=$1; $1=\"\"; sub(/^[[:space:]]+/,\"\"); if (tolower($0)==\"asterisk\") exit 1} END {if (NR<2) exit 1}'; }; "
            "step=container_processes; processes=$(sudo -n docker top \"$id\" -eo pid,comm); check_top \"$processes\"; "
            "attempt=0; identities=''; while :; do attempt=$((attempt+1)); "
            "rescan=0; checked_namespaces=''; pids=$(printf '%s\\n' \"$processes\" | awk 'NR>1 {print $1}'); "
            "for process in $pids; do "
            "step=process_identity; "
            "if ! stat=$(sudo -n cat \"/proc/$process/stat\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "start=$(printf '%s\\n' \"$stat\" | sed 's/^.*) //' | awk '{print $20}'); "
            "case $start in ''|*[!0-9]*) exit 1;; esac; "
            "if ! membership=$(sudo -n cat \"/proc/$process/cgroup\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "printf '%s\\n' \"$membership\" | awk -F: -v id=\"$full\" 'NF==3 {n=split($3,p,\"/\"); for(i=1;i<=n;i++) if ((p[i]==id && i>1 && p[i-1]==\"docker\") || p[i]==\"docker-\" id \".scope\") found=1} END {exit !found}' || exit 1; "
            "if ! ns=$(sudo -n readlink \"/proc/$process/ns/net\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "printf '%s\\n' \"$ns\" | grep -Eq '^net:\\[[0-9]+\\]$' || exit 1; "
            "identity=$(printf '%s\\n%s\\n' \"$start $ns\" \"$membership\" | sha256sum | awk '{print $1}'); "
            "prior=$(printf '%s\\n' \"$identities\" | awk -v pid=\"$process\" '$1==pid {print $2}'); "
            "[ -z \"$prior\" ] || [ \"$prior\" = \"$identity\" ]; "
            "if [ -z \"$prior\" ]; then identities=$(printf '%s\\n%s %s' \"$identities\" \"$process\" \"$identity\"); fi; "
            "if ! printf '%s\\n' \"$checked_namespaces\" | grep -Fxq \"$ns\"; then "
            "step=namespace_probe_failed; if ! listeners=$(sudo -n nsenter -t \"$process\" -n ss -lntu); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "step=namespace_malformed_ss; if check_ss \"$listeners\"; then :; else code=$?; if [ \"$code\" -eq 42 ]; then step=namespace_protected_listener; fi; exit 1; fi; "
            "checked_namespaces=$(printf '%s\\n%s' \"$checked_namespaces\" \"$ns\"); fi; "
            "step=process_identity; "
            "if ! ns_after=$(sudo -n readlink \"/proc/$process/ns/net\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "[ \"$ns\" = \"$ns_after\" ]; "
            "if ! stat_after=$(sudo -n cat \"/proc/$process/stat\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "[ \"$start\" = \"$(printf '%s\\n' \"$stat_after\" | sed 's/^.*) //' | awk '{print $20}')\" ]; "
            "if ! membership_after=$(sudo -n cat \"/proc/$process/cgroup\" 2>/dev/null); then if ! sudo -n test -e \"/proc/$process/stat\"; then rescan=1; break; else exit 1; fi; fi; "
            "[ \"$membership\" = \"$membership_after\" ]; "
            "done; "
            "if [ \"$rescan\" = 1 ]; then step=container_processes; [ \"$attempt\" -lt 12 ] || exit 1; processes=$(sudo -n docker top \"$id\" -eo pid,comm); check_top \"$processes\"; continue; fi; "
            "step=container_processes; after=$(sudo -n docker top \"$id\" -eo pid,comm); check_top \"$after\"; "
            "step=container_identity; "
            "[ \"$pid\" = \"$(sudo -n docker inspect --format '{{.State.Pid}}' \"$id\")\" ]; "
            "if [ \"$processes\" = \"$after\" ]; then break; fi; "
            "step=container_processes; [ \"$attempt\" -lt 12 ] || exit 1; processes=$after; done; "
            "done; "
            "step=container_inventory; raw=$(sudo -n docker ps -q); [ \"$containers\" = \"$(printf '%s\\n' \"$raw\" | sort)\" ]; "
            "printf 'NO_ASTERISK_CONFIRMED\\n'; fi; trap - EXIT"
        )
        args = ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=5', target, remote]
        if os.getuid() == 0:
            args = ['runuser', '-u', 'roomhacker', '--', *args]
        try:
            lines = output(args).splitlines()
        except subprocess.CalledProcessError as error:
            text = error.stderr or ''
            if isinstance(text, bytes):
                text = text.decode('utf-8', 'replace')
            match = re.search(r'(?m)^USERIO_IDLE_GUARD:(host_identity|native_asterisk|host_processes|host_listeners|container_inventory|container_identity|container_processes|process_identity|namespace_probe_failed|namespace_process_disappeared|namespace_malformed_ss|namespace_protected_listener)$', text)
            raise RuntimeError('idle guard refused: ' + (match.group(1) if match else 'remote_unavailable')) from None
        if not lines or lines[0].strip() != expected_hostname:
            raise RuntimeError('Asterisk host identity changed; telephone-call idle state unknown')
        if lines[1:] == ['NO_ASTERISK_CONFIRMED']:
            continue
        counts = []
        for line in lines[1:]:
            fields = line.strip().split()
            if len(fields) >= 3 and fields[1].lower() == 'active' and fields[2].lower().startswith('channel'):
                try: counts.append(int(fields[0]))
                except ValueError: pass
        if len(counts) != 1:
            raise RuntimeError('cannot read Asterisk active-call count; telephone-call idle state unknown')
        if counts[0] != 0:
            raise RuntimeError('active telephone call prevents cutover')
    # Call workers are long-lived backend processes, so their presence alone
    # does not mean a call is active. They persist a durable call receipt before
    # starting the worker. Refuse calls within their actual wall bound, including
    # the max_seconds + 240s transport deadline and 70s consumer shutdown grace.
    call_statuses = {'accepted', 'ringing', 'active', 'unknown'}
    now = time.time()
    for name in ('telegram-calls', 'matrix-calls', 'dion-calls'):
        for path in (Path('/var/lib/universal-userio') / name).glob('*/call.json'):
            try:
                record = json.loads(path.read_text())
                status = record.get('status')
                if status not in call_statuses:
                    continue
                started_at = float(record.get('started_at', record.get('created_at')))
                # Incoming Matrix admission stores a claim without the bound;
                # its answer request uses the fixed 120s transport contract.
                if name == 'matrix-calls' and record.get('direction') == 'incoming' and 'max_seconds' not in record:
                    max_seconds = 120
                else:
                    max_seconds = int(record['max_seconds'])
                upper_bound = 3600 if name == 'dion-calls' else 600
                if not 30 <= max_seconds <= upper_bound or now < started_at:
                    raise ValueError('call deadline is invalid')
                if now - started_at <= max_seconds + 310:
                    raise RuntimeError('active or unresolved RTC call prevents cutover')
            except RuntimeError:
                raise
            except Exception as error:
                raise RuntimeError('cannot establish RTC call idle state') from error
    remote_check = "python3 -c \"import pathlib,json; assert not any(json.loads(p.read_text())['status'] in {'accepted','waiting','recording','finalizing'} for p in pathlib.Path('" + TELEMOST_ROOT + "').glob('*/meeting.json')), 'active meeting prevents cutover'\""
    command(ssh_args(remote_check))


def _published_tip() -> str:
    """The fetched published main tip of the canonical repository."""
    return output(repo_git_argv(ROOT, 'rev-parse', 'origin/main'))


def _resolve_published_revision(revision):
    """Resolve the source revision of a build context.

    Without an explicit revision the checkout itself must be the published
    main commit, exactly as before. With one, the pinned revision replaces the
    checkout as the source of truth: it must name an immutable commit object
    that is exactly the fetched published tip, so no uncommitted file and no
    older commit can reach the release.
    """
    if revision is None:
        head = output(repo_git_argv(ROOT, 'rev-parse', 'HEAD'))
        if head != _published_tip():
            raise RuntimeError('build requires published main')
        return head, False
    if not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise RuntimeError('revision must be an immutable commit id')
    if output(repo_git_argv(ROOT, 'cat-file', '-t', revision)) != 'commit':
        raise RuntimeError('revision must name a commit object')
    if revision != _published_tip():
        raise RuntimeError('revision must equal the published origin/main tip')
    return revision, True


def _require_published_tip(revision: str) -> None:
    """The published tip must not move while the context is generated."""
    if _published_tip() != revision:
        raise RuntimeError('origin/main moved while the release context was generated')


DISPATCHER_FILES = (
    'userio_hermes_dispatcher.py',
    'userio_hermes_dispatcher_lib/__init__.py',
    'userio_hermes_dispatcher_lib/agent.py',
    'userio_hermes_dispatcher_lib/common.py',
    'userio_hermes_dispatcher_lib/dispatcher.py',
    'userio_hermes_dispatcher_lib/pending.py',
    'userio_hermes_dispatcher_lib/secretary.py',
    'userio_hermes_dispatcher_lib/userio.py',
)


def _dispatcher_input(archive: bytes, revision: str):
    """Use only the authorized public package in the already pinned Git archive."""
    with tarfile.open(fileobj=io.BytesIO(archive), mode='r:') as source:
        members = {member.name: member for member in source}
        present = [name for name in DISPATCHER_FILES if 'scripts/' + name in members]
        if not present:
            # Older revisions never had this optional public package. No foreign fallback.
            return {}, None
        if len(present) != len(DISPATCHER_FILES):
            raise RuntimeError('incomplete public dispatcher source package')
        additions = {}
        for name in DISPATCHER_FILES:
            member = members['scripts/' + name]
            target = 'deploy/containers/external/' + name
            if not member.isfile() or target in members:
                raise RuntimeError('invalid public dispatcher source package')
            additions[target] = source.extractfile(member).read()
        return additions, revision


def build_context(destination: Path, *, portable_voice=False, revision=None):
    revision, pinned = _resolve_published_revision(revision)
    archive = subprocess.check_output(repo_git_argv(ROOT, 'archive', '--format=tar', revision))
    if portable_voice:
        from voice_container import build_context as portable_context
        if pinned:
            _require_published_tip(revision)
        portable_context(ROOT, revision, archive, destination)
        return
    # The public dispatcher and its sibling modules come from this same pinned tree.
    additions, dispatcher_commit = _dispatcher_input(archive, revision)
    sys.path.insert(0, str(ROOT / 'scripts'))
    from runtime_release import build_manifest, native_core_source, native_server_source, native_read_store_source, native_provider_http_source, native_max_source, native_yandex_source
    # The manifest describes the very same committed tree the archive carries.
    native_core = bool(output(repo_git_argv(ROOT, 'ls-tree', '--name-only', revision, '--',
                                                     NATIVE_CORE_PACKAGING_MARKER)))
    native_server = native_core and bool(output(repo_git_argv(ROOT, 'ls-tree', '--name-only', revision, '--',
                                                           NATIVE_SERVER_PACKAGING_MARKER)))
    native_read_store = native_server and bool(output(repo_git_argv(ROOT, 'ls-tree', '--name-only', revision, '--', NATIVE_READ_STORE_MARKER)))
    native_provider_http = native_server and bool(output(repo_git_argv(ROOT, 'ls-tree', '--name-only', revision, '--', SMS_NATIVE_PROVIDER_MARKER)))
    native_yandex = native_server and bool(output(repo_git_argv(ROOT, "ls-tree", "--name-only", revision, "--", NATIVE_YANDEX_FACTORY_MARKER)))
    native_max = native_server and bool(output(repo_git_argv(ROOT, 'ls-tree', '--name-only', revision, '--', NATIVE_MAX_FACTORY_MARKER)))
    manifest = (build_manifest(ROOT, revision=revision, container_native=native_core) if pinned
                else build_manifest(ROOT, container_native=native_core))
    identity = {key: manifest[key] for key in ('schema_version', 'commit', 'manifest_sha256')}
    additions['deploy/containers/release.json'] = json.dumps(identity).encode()
    if pinned:
        _require_published_tip(revision)
    mode = 'w:gz' if destination.suffix == '.gz' else 'w'
    with tarfile.open(fileobj=io.BytesIO(archive), mode='r:') as source, tarfile.open(destination, mode) as target:
        for member in source:
            if (member.name.startswith(('src/', 'deploy/', 'scripts/', 'tools/userio-ocr/',
                                        'tools/dion-call-helper/', 'tools/userio-archive-intake/',
                                        'connectors/telegram-grammers/', 'rust/userio-mcp-facade/src/'))
                    or member.name in ('pyproject.toml', 'setup.cfg', 'MANIFEST.in', 'LICENSE', 'Dockerfile', '.dockerignore',
                                       'rust/userio-mcp-facade/Cargo.toml', 'rust/userio-mcp-facade/Cargo.lock')
                    or (native_core and native_core_source(member.name))
                    or (native_server and native_server_source(member.name)
                        and (native_read_store or not native_read_store_source(member.name))
                        and (native_provider_http or not native_provider_http_source(member.name))
                        and (native_max or not native_max_source(member.name))
                        and (native_yandex or not native_yandex_source(member.name)))):
                target.addfile(member, source.extractfile(member) if member.isfile() else None)
        for name, data in additions.items():
            info = tarfile.TarInfo(name); info.size = len(data)
            info.mode = 0o755 if name == 'deploy/containers/external/userio_hermes_dispatcher.py' else 0o644
            target.addfile(info, io.BytesIO(data))
    print(json.dumps({'context': str(destination), 'commit': revision,
        'dispatcher_commit': dispatcher_commit,
        'context_sha256': hashlib.sha256(destination.read_bytes()).hexdigest()}))


def compose(*args, env=None):
    options = {} if env is None else {'env': env}
    return command(['docker', 'compose', '-f', ROOT / 'compose.yaml', '-f', CONFIG / 'compose.host.json', *args], **options)


def backup_sqlite(path: Path):
    original = sqlite3.connect(str(path))
    backup = sqlite3.connect(str(BACKUP / path.name))
    try:
        original.backup(backup)
    finally:
        backup.close(); original.close()


# Allow one health probe and the next Compose health interval after
# the primary's readiness window. Overrides must also fit the external
# orchestrator's startup and healthcheck grace periods.
RELEASE_HEALTH_MARGIN_SECONDS = 45


def validated_readiness_seconds(*configs: dict) -> tuple[int, ...]:
    # The release helper is also run directly from a checkout on the host,
    # where the installed package can be the previous release. Load the
    # authoritative validator from this reviewed source, not site-packages.
    validator = runpy.run_path(str(ROOT / 'src/universal_userio/container_runtime.py'))['readiness_timeout']
    return tuple(validator(config) for config in configs)


def release_readiness_budget(config: dict) -> int:
    return validated_readiness_seconds(config)[0] + RELEASE_HEALTH_MARGIN_SECONDS


def wait_backend_health(wait_timeout, is_running, failure):
    deadline = time.monotonic() + wait_timeout
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            result = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-m',
                                     'universal_userio.container_runtime', '--health'],
                                    capture_output=True, timeout=min(25, remaining))
            healthy = result.returncode == 0
        except subprocess.TimeoutExpired:
            healthy = False
        if not is_running():
            break
        if healthy and time.monotonic() <= deadline:
            return
        time.sleep(min(2, max(0, deadline - time.monotonic())))
    raise RuntimeError(failure)


def cutover():
    baseline = json.loads((CONFIG / 'baseline.json').read_text())
    if not baseline.get('voice_units'):
        raise RuntimeError('prepare all three roles before cutover')
    backend_seconds, voice_seconds = validated_readiness_seconds(
        json.loads((CONFIG / 'processes.json').read_text()), json.loads((CONFIG / 'voice.json').read_text()))
    wait_timeout = max(backend_seconds, voice_seconds) + RELEASE_HEALTH_MARGIN_SECONDS
    compose_env = dict(os.environ, USERIO_BACKEND_HEALTH_START_PERIOD=f'{backend_seconds}s',
                       USERIO_VOICE_HEALTH_START_PERIOD=f'{voice_seconds}s')
    assert_idle()
    if (CONFIG / 'cutover.json').exists():
        raise RuntimeError('cutover was already attempted; inspect receipt before any further action')
    # Record ownership before the first service stop. Retrying this function
    # cannot silently replay the transition or change its baseline.
    private_json(CONFIG / 'cutover.json', {'started_at': time.time(), 'status': 'switching'})
    BACKUP.mkdir(mode=0o700, parents=True, exist_ok=True)
    proxy = Path('/etc/nginx/sites-available/msg.bezrabotnyi.com')
    shutil.copy2(proxy, BACKUP / 'nginx.conf')
    try:
        command(['systemctl', 'stop', *baseline['voice_units'], *baseline['retired_units']])
        command(['systemctl', 'stop', *[u for u in baseline['units'] if u != 'universal-userio.service']])
        command(['systemctl', 'stop', 'universal-userio.service'])
        if baseline['rtc_active']:
            command(ssh_args('systemctl --user stop userio-telemost.service'))
            target = Path('/var/lib/universal-userio/telemost-worker'); target.mkdir(mode=0o700, exist_ok=True)
            data = subprocess.check_output(ssh_args('tar --exclude=worker.sock -cf - -C ' + TELEMOST_ROOT + ' .'))
            with tarfile.open(fileobj=io.BytesIO(data)) as tar:
                # The existing local archive contains owned relative paths only.
                for member in tar.getmembers():
                    if member.name.startswith('/') or '..' in Path(member.name).parts or member.issym() or member.islnk():
                        raise RuntimeError('unexpected RTC archive member')
                tar.extractall(target)
            command(['chown', '-R', '1000:1000', target])
        for path in (Path('/var/lib/universal-userio/userio.sqlite3'),
                     Path('/var/lib/userio-matrix-bridge/bridge.sqlite3'),
                     Path('/var/lib/hermes-userio-dispatcher/pending-requests.sqlite3')):
            if path.exists():
                backup_sqlite(path)
        install_platform_helper()
        marker = Path('/opt/universal-userio/.userio-containerized')
        marker.write_text('UserIO backend/frontend/voice are managed by Docker Compose.\n')
        marker.chmod(0o644)
        compose('up', '-d', '--no-build', '--wait', '--wait-timeout', str(wait_timeout), env=compose_env)
        text = proxy.read_text()
        old = '    location / {\n        proxy_pass http://127.0.0.1:18093;'
        new = '    location / {\n        proxy_pass http://127.0.0.1:18094;'
        if old not in text:
            raise RuntimeError('the expected owned ingress location changed')
        proxy.write_text(text.replace(old, new))
        command(['nginx', '-t'])
        command(['systemctl', 'reload', 'nginx'])
        marker = Path('/opt/universal-userio/.userio-containerized')
        marker.write_text('UserIO backend/frontend/voice are managed by Docker Compose.\n')
        marker.chmod(0o644)
        private_json(CONFIG / 'cutover.json', {'started_at': time.time(), 'status': 'containers_running',
                                             'rollback': 'sudo python3 scripts/container_release.py rollback'})
        print(json.dumps({'containers_running': True, 'old_units_stopped': len(baseline['units'])}))
    except BaseException:
        rollback()
        raise


def rollback():
    baseline = json.loads((CONFIG / 'baseline.json').read_text())
    compose('down')
    Path('/opt/universal-userio/.userio-containerized').unlink(missing_ok=True)
    if PLATFORM_DROPIN.exists():
        PLATFORM_DROPIN.unlink()
        Path('/usr/local/lib/userio-container-platform.py').unlink(missing_ok=True)
        command(['systemctl', 'daemon-reload'])
    proxy = BACKUP / 'nginx.conf'
    if proxy.exists():
        shutil.copy2(proxy, '/etc/nginx/sites-available/msg.bezrabotnyi.com')
        command(['nginx', '-t']); command(['systemctl', 'reload', 'nginx'])
    # State is shared with the containers. Never restore an old database over
    # newly accepted messages/receipts; these backups are forensic recovery only.
    command(['systemctl', 'start', 'universal-userio.service'])
    command(['systemctl', 'start', *[u for u in baseline['units'] if u != 'universal-userio.service']])
    if baseline.get('voice_units'):
        command(['systemctl', 'start', *baseline['voice_units'], *baseline.get('retired_units', [])])
    if baseline['rtc_active']:
        target = Path('/var/lib/universal-userio/telemost-worker')
        if target.exists():
            data = subprocess.check_output(['tar', '--exclude=worker.sock', '-cf', '-', '-C', str(target), '.'])
            command(ssh_args('tar -xf - -C ' + TELEMOST_ROOT), input=data)
        command(ssh_args('systemctl --user start userio-telemost.service'))
        if (CONFIG / 'accepted.json').exists():
            command(ssh_args('systemctl --user enable userio-telemost.service'))
    if (CONFIG / 'accepted.json').exists():
        for key in ('enabled', 'voice_enabled', 'retired_enabled', 'inactive_enabled'):
            units = [u for u, value in baseline.get(key, {}).items() if value == 'enabled']
            if units: command(['systemctl', 'enable', *units])
    private_json(CONFIG / 'cutover.json', {'status': 'rolled_back', 'at': time.time()})


def finalize():
    baseline = json.loads((CONFIG / 'baseline.json').read_text())
    if json.loads((CONFIG / 'cutover.json').read_text())['status'] != 'containers_running':
        raise RuntimeError('only an accepted active migration can be finalized')
    compose('ps')
    units = [*baseline['units'], *baseline['voice_units'], *baseline['retired_units'],
             *baseline.get('inactive_enabled', {})]
    for unit in units:
        if unit == 'agentcall-gatewayd.service':
            continue  # Retained only as the native one-shot phone lease adapter.
        directory = Path('/etc/systemd/system') / (unit + '.d')
        directory.mkdir(exist_ok=True)
        (directory / 'userio-containerized.conf').write_text(
            '[Unit]\nConditionPathExists=!/opt/universal-userio/.userio-containerized\n')
    command(['systemctl', 'daemon-reload'])
    command(['systemctl', 'disable', *units])
    if baseline['rtc_active']:
        command(ssh_args('systemctl --user disable userio-telemost.service'))
    private_json(CONFIG / 'accepted.json', {'at': time.time(), 'containers': ['backend', 'frontend', 'voice']})


def replace_backend(*, image: str, revision: str, expected_container: str, receipt_directory: Path):
    import fcntl
    with open('/run/lock/userio-backend-release.lock', 'a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('another routine backend replacement is active') from error
        _replace_backend_locked(image=image, revision=revision, expected_container=expected_container,
                                receipt_directory=receipt_directory)



def _backend_resume_snapshot_proof(*, baseline: dict, intent: dict,
                                   candidate: dict, current: dict,
                                   revision: str, expected_container: str,
                                   current_accounts: list[str],
                                   current_others: dict,
                                   original_compose: bytes,
                                   current_compose: bytes) -> dict:
    """Pure fail-closed proof of a partially installed but healthy backend.

    No Docker, network, shell or file mutation is performed here.
    """
    if not all(isinstance(row, dict) for row in (baseline, intent, candidate, current)):
        raise RuntimeError('backend recovery evidence is malformed')
    old = baseline.get('backend')
    others = baseline.get('others')
    if not isinstance(old, dict) or not isinstance(others, dict):
        raise RuntimeError('backend recovery baseline is incomplete')
    if (intent.get('revision') != revision
            or intent.get('expected_container') != old.get('Id')
            or baseline.get('image_id') != intent.get('image_id')
            or candidate.get('Id') != expected_container
            or current.get('Id') != expected_container
            or candidate.get('Image') != intent.get('image_id')
            or current.get('Image') != intent.get('image_id')
            or not current.get('State', {}).get('Running')):
        raise RuntimeError('backend recovery candidate or target changed')
    image = candidate.get('Config', {}).get('Image')
    if not isinstance(image, str) or not image.startswith('universal-userio-backend:sha-'):
        raise RuntimeError('backend recovery image identity unavailable')
    expected = _backend_replacement_config(old['Config'], image=image, revision=revision)
    def normalized_host(value):
        node = dict(value)
        if node.get('OomKillDisable') is None:
            node['OomKillDisable'] = False
        return node
    if (current.get('Config') != expected
            or candidate.get('Config') != expected
            or normalized_host(current.get('HostConfig') or {}) != normalized_host(old['HostConfig'])
            or sorted(current.get('Mounts') or [], key=lambda item: item['Destination'])
               != sorted(old.get('Mounts') or [], key=lambda item: item['Destination'])):
        raise RuntimeError('backend recovery configuration or mounts changed')
    if sorted(current_accounts) != sorted(baseline.get('account_ids') or []):
        raise RuntimeError('backend recovery account identity differs')
    if not isinstance(current_others, dict) or set(current_others) != set(others):
        raise RuntimeError('backend recovery unrelated-container inventory changed')
    for name, prior in others.items():
        now = current_others[name]
        if any(now.get(k) != prior.get(k) for k in ('Id', 'Image', 'Config', 'HostConfig')):
            raise RuntimeError('backend recovery unrelated-container configuration changed')
    configured = json.loads(original_compose)
    configured.setdefault('services', {}).setdefault('backend', {})['image'] = image
    installed = json.dumps(configured, indent=2).encode()
    if current_compose not in (original_compose, installed):
        raise RuntimeError('backend recovery compose differs from both permitted versions')
    return {'image': image, 'image_id': intent['image_id'],
            'container_id': current['Id'],
            'previous_image_id': old['Image'],
            'installed_compose': installed,
            'compose_update_needed': current_compose == original_compose}


def reconcile_backend(*, revision: str, expected_container: str,
                      receipt_directory: Path, dry_run: bool = False):
    """Finish a verified interrupted backend replacement without another restart.

    The supported recovery takes exactly the prior intent/backup/created candidate
    and verifies source, all original runtime identities, health and accounts.
    It never replays a send, touches the UserIO DB or substitutes a new image.
    """
    import fcntl
    import urllib.request
    import tempfile
    if os.getuid() != 0:
        raise RuntimeError('backend recovery requires root')
    with open('/run/lock/userio-backend-release.lock', 'a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('another routine backend replacement is active') from error
        source_root = Path('/var/backups/universal-userio').resolve(strict=True)
        if receipt_directory.is_symlink():
            raise RuntimeError('backend recovery directory cannot be a symlink')
        directory = receipt_directory.resolve(strict=True)
        if directory == source_root or not directory.is_relative_to(source_root):
            raise RuntimeError('backend recovery path is outside protected backup root')
        info = directory.stat()
        if info.st_uid != 0 or stat.S_IMODE(info.st_mode) != 0o700:
            raise RuntimeError('backend recovery backup directory owner/mode is unsafe')
        documents = {}
        for name in ('baseline.json', 'compose.host.json', 'intent.json', 'candidate.json'):
            item = directory / name
            if item.is_symlink() or not item.is_file():
                raise RuntimeError('backend recovery artifact missing or symlinked')
            entry = item.stat()
            if entry.st_uid != 0 or stat.S_IMODE(entry.st_mode) != 0o600:
                raise RuntimeError('backend recovery artifact owner/mode is unsafe')
            documents[name] = item.read_bytes()
        if (directory / 'receipt.json').exists():
            raise RuntimeError('release already has a receipt; use the normal idempotent verification')
        base = json.loads(documents['baseline.json'])
        intent = json.loads(documents['intent.json'])
        candidate = json.loads(documents['candidate.json'])
        if not re.fullmatch(r'[a-f0-9]{40}', revision):
            raise RuntimeError('backend recovery revision must be an immutable commit')
        if not re.fullmatch(r'[a-f0-9]{64}', expected_container):
            raise RuntimeError('backend recovery candidate container ID invalid')
        if output(repo_git_argv(ROOT, 'cat-file', '-t', revision)) != 'commit':
            raise RuntimeError('backend recovery source object not a commit')
        command(repo_git_argv(ROOT, 'merge-base', '--is-ancestor', revision, 'origin/main'))
        image = str(candidate.get('Config', {}).get('Image') or '')
        inspected = subprocess.run(['docker', 'image', 'inspect', '--format', '{{.Id}}', image],
                                   capture_output=True, text=True, timeout=12, check=True).stdout.strip()
        if inspected != intent.get('image_id'):
            raise RuntimeError('backend recovery image tag no longer matches intent')
        # Reprove the image bytes against the original published immutable source.
        recorded = base.get('candidate') or {}
        sources = backend_recovery_hash_paths(revision, recorded.get('hashes', {}))
        expected_hashes = {}
        for source in sources:
            blob = subprocess.check_output(repo_git_argv(ROOT, 'show', revision + ':' + source), timeout=12)
            target = backend_source_target(source)
            expected_hashes[target] = hashlib.sha256(blob).hexdigest()
        if (recorded.get('hashes') != expected_hashes
                or (recorded.get('release') or {}).get('commit') != revision):
            raise RuntimeError('backend recovery source provenance differs from baseline')
        def docker_inspect(name):
            process = subprocess.run(['docker', 'inspect', name], capture_output=True,
                                     timeout=15, check=True)
            entries = json.loads(process.stdout)
            if len(entries) != 1:
                raise RuntimeError('backend recovery Docker identity unavailable')
            return entries[0]
        current = docker_inspect('userio-backend')
        active_others = {name: docker_inspect(name) for name in base['others']}
        # Hash the actual installed sources in the already running container.
        code = ('import hashlib,pathlib,json;paths=' + repr(list(expected_hashes))
                + ';print(json.dumps({p:hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest() for p in paths}))')
        process = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-c', code],
                                 capture_output=True, text=True, timeout=25, check=True)
        if json.loads(process.stdout) != expected_hashes:
            raise RuntimeError('backend recovery installed source hash mismatch')
        if NATIVE_CORE_PACKAGING_MARKER in sources:
            artifact = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-I',
                                       backend_source_target(NATIVE_CORE_PACKAGING_MARKER)],
                                      capture_output=True, text=True, timeout=15, check=True)
            digest = recorded.get('native_core_abi3_sha256')
            if not isinstance(digest, str) or not re.fullmatch(r'[a-f0-9]{64}', digest) or json.loads(artifact.stdout) != {'native_core_abi3_sha256': digest}:
                raise RuntimeError('backend recovery installed native core differs from baseline')
        if NATIVE_SERVER_PACKAGING_MARKER in sources:
            artifact = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-I',
                                       backend_source_target(NATIVE_SERVER_PACKAGING_MARKER)],
                                      capture_output=True, text=True, timeout=15, check=True)
            digest = recorded.get('native_server_sha256')
            if not isinstance(digest, str) or not re.fullmatch(r'[a-f0-9]{64}', digest) or json.loads(artifact.stdout) != {'native_server_sha256': digest}:
                raise RuntimeError('backend recovery inactive native executable differs from baseline')
        marker = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-c',
                                 'import pathlib;print(pathlib.Path("/opt/universal-userio/.userio-release.json").read_text())'],
                                capture_output=True, text=True, timeout=15, check=True)
        if json.loads(marker.stdout) != recorded['release']:
            raise RuntimeError('backend recovery installed manifest differs from baseline')
        health = subprocess.run(['docker', 'exec', 'userio-backend', 'python', '-m',
                                 'universal_userio.container_runtime', '--health'],
                                capture_output=True, timeout=25, check=False)
        if health.returncode:
            raise RuntimeError('backend recovery supervisor is unhealthy')
        processes = json.loads((CONFIG / 'processes.json').read_text())['processes']
        telegram = next(row for row in processes if row['name'] == 'telegram')
        environment = telegram.get('environment', telegram.get('env', {}))
        req = urllib.request.Request('http://127.0.0.1:18093/v1/accounts',
            headers={'Authorization': 'Bearer ' + environment['USERIO_API_TOKEN']})
        with urllib.request.urlopen(req, timeout=20) as response:
            accounts_payload = json.load(response)
        rows = accounts_payload['accounts'] if isinstance(accounts_payload, dict) else accounts_payload
        account_ids = sorted(row['id'] for row in rows)
        current_compose = (CONFIG / 'compose.host.json').read_bytes()
        proof = _backend_resume_snapshot_proof(baseline=base, intent=intent,
            candidate=candidate, current=current, revision=revision,
            expected_container=expected_container, current_accounts=account_ids,
            current_others=active_others,
            original_compose=documents['compose.host.json'],
            current_compose=current_compose)
        public = {'status': 'ready' if dry_run else 'installed', 'revision': revision,
            'image': proof['image'], 'image_id': proof['image_id'],
            'container_id': proof['container_id'],
            'previous_image_id': proof['previous_image_id'],
            'compose_sha256': hashlib.sha256(proof['installed_compose']).hexdigest(),
            'supervisor_healthy': True, 'account_ids_unchanged': True,
            'frontend_voice_configuration_unchanged': True,
            'backup': str(directory)}
        if dry_run:
            print(json.dumps(dict(public, source_hashes_verified=len(expected_hashes),
                compose_update_needed=proof['compose_update_needed'])))
            return
        # Compare-and-swap the old config: no other config owner may intervene.
        if (CONFIG / 'compose.host.json').read_bytes() != current_compose:
            raise RuntimeError('backend recovery compose changed after preflight')
        # The lease is a coordination fence, not a substitute for a fresh
        # in-process Docker CAS before committing the persistent service pointer.
        final_container = docker_inspect('userio-backend')
        if (final_container.get('Id') != current.get('Id')
                or final_container.get('Image') != current.get('Image')
                or final_container.get('Config') != current.get('Config')
                or not final_container.get('State', {}).get('Running')):
            raise RuntimeError('backend recovery canonical container changed after proof')
        if proof['compose_update_needed']:
            fd, temp = tempfile.mkstemp(prefix='.compose.backend-recovery-', dir=CONFIG)
            try:
                os.fchmod(fd, 0o600)
                with os.fdopen(fd, 'wb') as stream:
                    stream.write(proof['installed_compose'])
                    stream.flush()
                    os.fsync(stream.fileno())
                os.replace(temp, CONFIG / 'compose.host.json')
                folder = os.open(CONFIG, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(folder)
                finally:
                    os.close(folder)
            finally:
                if os.path.exists(temp):
                    os.unlink(temp)
        # Atomic private receipt; retries after interruption are safe to inspect.
        fd, temp = tempfile.mkstemp(prefix='.receipt.backend-recovery-', dir=directory)
        try:
            os.fchmod(fd, 0o600)
            with os.fdopen(fd, 'w') as stream:
                json.dump(public, stream, ensure_ascii=False, indent=2)
                stream.flush()
                os.fsync(stream.fileno())
            if (directory / 'receipt.json').exists():
                raise RuntimeError('backend recovery receipt appeared concurrently')
            os.replace(temp, directory / 'receipt.json')
            fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
        finally:
            if os.path.exists(temp):
                os.unlink(temp)
        print(json.dumps(public))


def _backend_replacement_config(previous: dict, *, image: str, revision: str) -> dict:
    """Keep runtime settings exact while recording the reviewed image revision."""
    labels = dict(previous.get('Labels') or {})
    labels['org.opencontainers.image.revision'] = revision
    return dict(previous, Image=image, Labels=labels)


def _archive_docker_json(args, description):
    """Read one Docker JSON response without ever surfacing daemon error text."""
    try:
        result = subprocess.run(['docker', *args], capture_output=True, check=False, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(f'cannot read {description} from Docker') from error
    if result.returncode:
        raise RuntimeError(f'cannot read {description} from Docker')
    try:
        return result.stdout, json.loads(result.stdout)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise RuntimeError(f'invalid Docker {description} response') from error


def _archive_docker_text(args, description):
    """Read bounded plain-text Docker output without exposing daemon errors."""
    try:
        result = subprocess.run(['docker', *args], capture_output=True, check=False, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(f'cannot read {description} from Docker') from error
    if result.returncode:
        raise RuntimeError(f'cannot read {description} from Docker')
    return result.stdout


def _archive_container(name):
    raw, rows = _archive_docker_json(['inspect', '--type', 'container', name], f'container {name}')
    if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
        raise RuntimeError(f'container {name} is missing or ambiguous')
    return raw, rows[0]


def _archive_image(image_id):
    raw, rows = _archive_docker_json(['image', 'inspect', image_id], 'image metadata')
    if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
        raise RuntimeError('image metadata is missing or ambiguous')
    return raw, rows[0]


def _redacted_config(value, key=None):
    """Build a non-secret projection for the manifest fingerprint only."""
    if key and SECRET_FIELD.search(str(key)):
        return '<redacted>'
    if isinstance(value, dict):
        return {str(k): _redacted_config(v, str(k)) for k, v in sorted(value.items(), key=lambda item: str(item[0]))}
    if isinstance(value, (list, tuple)):
        result = []
        for item in value:
            if isinstance(item, str) and '=' in item:
                name, raw = item.split('=', 1)
                result.append(name + ('=<redacted>' if SECRET_FIELD.search(name) else '=' + raw))
            else:
                result.append(_redacted_config(item))
        return result
    if isinstance(value, str):
        text = re.sub(r'(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+', r'\1<redacted>', value)
        text = re.sub(r'(://)[^/@\s]+@', r'\1<redacted>@', text)
        return text
    return value


def _archive_hash(data):
    return hashlib.sha256(data).hexdigest()


def _archive_canonical_mounts(container):
    """Normalize Docker's unordered Mounts array without dropping any fields."""
    mounts = container.get('Mounts')
    if not isinstance(mounts, list) or any(not isinstance(mount, dict) for mount in mounts):
        raise RuntimeError('live Voice container mount metadata is invalid')
    try:
        return sorted(mounts, key=lambda mount: json.dumps(
            mount, sort_keys=True, ensure_ascii=False, separators=(',', ':')))
    except (TypeError, ValueError) as error:
        raise RuntimeError('live Voice container mount metadata is invalid') from error


def _archive_read_file(path: Path, *, max_bytes=512 * 1024 * 1024):
    """Read through the process mount namespace and bind the bytes to an inode."""
    flags = os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0)
    try:
        descriptor = os.open(path, flags)
        with os.fdopen(descriptor, 'rb') as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode):
                raise RuntimeError('mounted archive input is not a regular file')
            data = stream.read(max_bytes + 1)
    except OSError as error:
        raise RuntimeError('mounted archive input is unavailable') from error
    if len(data) > max_bytes:
        raise RuntimeError('mounted archive input exceeds archive bounds')
    identity = {'device': info.st_dev, 'inode': info.st_ino, 'size': info.st_size, 'mtime_ns': info.st_mtime_ns}
    return data, identity


def _archive_read_container_file(process_identity, container_path, *, max_bytes=512 * 1024 * 1024):
    """Read a container path with openat-style traversal confined to its root."""
    logical = PurePosixPath(str(container_path))
    if not logical.is_absolute() or any(part == '..' for part in logical.parts):
        raise RuntimeError('container file path is not a safe absolute path')
    root_path = VOICE_PROC_ROOT / str(process_identity['pid']) / 'root'
    directory_flags = os.O_RDONLY | os.O_DIRECTORY | getattr(os, 'O_CLOEXEC', 0)
    nofollow = getattr(os, 'O_NOFOLLOW', 0)
    try:
        root_fd = os.open(root_path, directory_flags)
    except OSError as error:
        raise RuntimeError('container root is unavailable') from error

    dir_fds = [root_fd]
    resolved = []
    pending = [part for part in logical.parts[1:] if part not in {'', '.'}]
    links = []
    link_count = 0
    try:
        if not pending:
            raise RuntimeError('container file path has no filename')
        while pending:
            component = pending.pop(0)
            if component in {'', '.'}:
                continue
            if component == '..' or '/' in component:
                raise RuntimeError('container symlink escapes its root')
            parent_fd = dir_fds[-1]
            try:
                before = os.stat(component, dir_fd=parent_fd, follow_symlinks=False)
            except OSError as error:
                raise RuntimeError('container mounted file is unavailable') from error
            if stat.S_ISLNK(before.st_mode):
                link_count += 1
                if link_count > 40:
                    raise RuntimeError('container path has too many symlinks')
                target = os.readlink(component, dir_fd=parent_fd)
                if not target or '\x00' in target:
                    raise RuntimeError('container symlink target is invalid')
                links.append({'path': '/' + '/'.join([*resolved, component]), 'target': target})
                target_path = PurePosixPath(target)
                target_parts = [part for part in target_path.parts if part not in {'', '.', '/'}]
                if any(part == '..' for part in target_parts):
                    raise RuntimeError('container symlink escapes its root')
                if target_path.is_absolute():
                    for descriptor in dir_fds[1:]:
                        os.close(descriptor)
                    dir_fds = [root_fd]
                    resolved = []
                pending = target_parts + pending
                continue

            final = not pending
            if final:
                if not stat.S_ISREG(before.st_mode):
                    raise RuntimeError('container mounted input is not a regular file')
                flags = os.O_RDONLY | nofollow | getattr(os, 'O_CLOEXEC', 0)
            else:
                if not stat.S_ISDIR(before.st_mode):
                    raise RuntimeError('container path parent is not a directory')
                flags = directory_flags | nofollow
            try:
                descriptor = os.open(component, flags, dir_fd=parent_fd)
                opened = os.fstat(descriptor)
            except OSError as error:
                raise RuntimeError('container mounted path changed during traversal') from error
            if (opened.st_dev, opened.st_ino) != (before.st_dev, before.st_ino):
                os.close(descriptor)
                raise RuntimeError('container mounted path changed during traversal')
            if final:
                try:
                    with os.fdopen(descriptor, 'rb') as stream:
                        data = stream.read(max_bytes + 1)
                        after = os.fstat(stream.fileno())
                except OSError as error:
                    raise RuntimeError('container mounted file is unavailable') from error
                if len(data) > max_bytes:
                    raise RuntimeError('container mounted file exceeds archive bounds')
                identity = {'device': opened.st_dev, 'inode': opened.st_ino, 'size': opened.st_size,
                            'mtime_ns': opened.st_mtime_ns,
                            'resolved_container_path': '/' + '/'.join([*resolved, component])}
                if (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns) != (
                        opened.st_dev, opened.st_ino, opened.st_size, opened.st_mtime_ns):
                    raise RuntimeError('container mounted file changed while being read')
                return data, identity, links
            dir_fds.append(descriptor)
            resolved.append(component)
        raise RuntimeError('container mounted file path did not resolve to a file')
    finally:
        for descriptor in reversed(dir_fds):
            try:
                os.close(descriptor)
            except OSError:
                pass


def _archive_directory_identity(path: Path):
    try:
        info = path.lstat()
    except OSError as error:
        raise RuntimeError('mounted archive directory is unavailable') from error
    if not stat.S_ISDIR(info.st_mode):
        raise RuntimeError('mounted archive path is not a directory')
    return {'device': info.st_dev, 'inode': info.st_ino}


def _archive_verify_file(path: Path, expected_hash: str):
    try:
        data, _ = _archive_read_file(path)
    except RuntimeError:
        return False
    return _archive_hash(data) == expected_hash


def _archive_rename_noreplace(source: Path, destination: Path):
    """Publish a completed archive atomically, refusing any existing target."""
    import ctypes
    import errno

    libc = ctypes.CDLL(None, use_errno=True)
    renameat2 = getattr(libc, 'renameat2', None)
    if renameat2 is None:
        raise RuntimeError('atomic no-overwrite archive publication is unsupported')
    renameat2.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    renameat2.restype = ctypes.c_int
    result = renameat2(-100, os.fsencode(source), -100, os.fsencode(destination), 1)  # AT_FDCWD, RENAME_NOREPLACE
    if result != 0:
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            raise RuntimeError('archive destination already exists; reconcile before retrying')
        raise RuntimeError('cannot atomically publish completed Voice archive')


def _archive_process_identity(container):
    """Identify the exact init process and mount namespace exposed by Docker."""
    pid = container.get('State', {}).get('Pid')
    if type(pid) is not int or pid <= 1:
        raise RuntimeError('running Voice container has no usable init PID')
    proc = VOICE_PROC_ROOT / str(pid)
    try:
        raw = (proc / 'stat').read_bytes()
        close = raw.rfind(b')')
        fields = raw[close + 2:].split()
        start_time = int(fields[19])
        mount_namespace_inode = (proc / 'ns' / 'mnt').stat().st_ino
        if not (proc / 'root').is_dir():
            raise OSError('container root is unavailable')
    except (OSError, ValueError, IndexError) as error:
        raise RuntimeError('cannot identify the live Voice mount namespace') from error
    return {'pid': pid, 'start_time': start_time, 'mount_namespace_inode': mount_namespace_inode}


def _archive_container_view_path(container, destination):
    """Return a lexical /proc/PID/root path; never realpath proc's magic link."""
    identity = _archive_process_identity(container)
    logical = PurePosixPath(str(destination))
    if not logical.is_absolute() or any(part in {'.', '..'} for part in logical.parts):
        raise RuntimeError('container mount destination is not a safe absolute path')
    return VOICE_PROC_ROOT / str(identity['pid']) / 'root' / Path(*logical.parts[1:])


def _archive_has_owner_mode(path: Path, mode: int):
    info = path.stat()
    return info.st_uid == 0 and info.st_gid == 0 and stat.S_IMODE(info.st_mode) == mode


def _archive_root_is_safe(path: Path):
    info = path.stat()
    return info.st_uid == 0 and info.st_gid == 0 and not (info.st_mode & 0o022)


def _archive_write(root: Path, relative: str, data: bytes):
    path = root / relative
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chown(path.parent, 0, 0)
    os.chmod(path.parent, 0o700)
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    os.fchown(descriptor, 0, 0)
    with os.fdopen(descriptor, 'wb') as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    os.chmod(path, 0o600)
    return _archive_hash(data)


def _archive_write_json(root: Path, relative: str, value):
    data = (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + '\n').encode()
    return _archive_write(root, relative, data)


def _archive_tree(root: Path):
    """Hash a mounted source tree without copying its source or executing it."""
    if not root.is_dir():
        raise RuntimeError('mounted SDK source is not a directory')
    entries = []
    byte_count = 0
    root_identity = _archive_directory_identity(root)
    for path in sorted(root.rglob('*')):
        if '.git' in path.relative_to(root).parts:
            continue
        if len(entries) >= 10000:
            raise RuntimeError('mounted SDK source exceeds archive bounds')
        if path.is_symlink():
            entries.append({'path': path.relative_to(root).as_posix(), 'symlink': os.readlink(path)})
        elif path.is_file():
            data, identity = _archive_read_file(path)
            byte_count += len(data)
            if byte_count > 512 * 1024 * 1024:
                raise RuntimeError('mounted SDK source exceeds archive bounds')
            entries.append({'path': path.relative_to(root).as_posix(), 'sha256': _archive_hash(data),
                            'size': len(data), 'device': identity['device'], 'inode': identity['inode']})
    if not entries:
        raise RuntimeError('mounted SDK source is empty')
    encoded = json.dumps(entries, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode()
    return entries, _archive_hash(encoded), byte_count, root_identity


def _archive_mount(container, destination_prefix, *, exact=False):
    mounts = [m for m in container.get('Mounts', []) if isinstance(m, dict)
              and (str(m.get('Destination', '')) == destination_prefix if exact
                   else str(m.get('Destination', '')).startswith(destination_prefix))]
    if len(mounts) != 1:
        raise RuntimeError(f'expected one mounted source for {destination_prefix}')
    mount = mounts[0]
    source = Path(str(mount.get('Source', '')))
    if not source.is_absolute():
        raise RuntimeError(f'mounted source unavailable for {destination_prefix}')
    return mount, source


def _archive_config_sources(container):
    sources = {}
    for mount in container.get('Mounts', []):
        if not isinstance(mount, dict):
            continue
        destination = str(mount.get('Destination', ''))
        source = Path(str(mount.get('Source', '')))
        if not source.is_absolute():
            continue
        if destination == VOICE_CONFIG_DESTINATION:
            mounted_root = _archive_container_view_path(container, destination)
            _archive_directory_identity(mounted_root)
            for name in VOICE_CONFIG_FILES:
                path = mounted_root / name
                if not path.is_file() or path.is_symlink():
                    raise RuntimeError(f'required mounted config is missing: {name}')
                sources[f'userio-containers/{name}'] = {
                    'path': path, 'mount_source': str(source), 'mount_destination': destination}
        elif destination in VOICE_SECRETARY_CONFIGS:
            path = _archive_container_view_path(container, destination)
            if not path.is_file() or path.is_symlink():
                raise RuntimeError('mounted Secretary configuration is unavailable')
            sources[destination.rsplit('/', 1)[1]] = {
                'path': path, 'mount_source': str(source), 'mount_destination': destination}
    if not all(f'userio-containers/{name}' in sources for name in VOICE_CONFIG_FILES):
        raise RuntimeError('effective UserIO Voice config mount is incomplete')
    return sources


def archive_voice(receipt_directory: Path):
    """Serialize archive-only snapshots; never stop or recreate userio-voice."""
    import fcntl

    if os.geteuid() != 0:
        raise RuntimeError('archive-voice requires root')
    descriptor = os.open(VOICE_ARCHIVE_LOCK, os.O_WRONLY | os.O_CREAT, 0o600)
    os.fchown(descriptor, 0, 0)
    os.fchmod(descriptor, 0o600)
    with os.fdopen(descriptor, 'w') as lock:
        try:
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('another Voice archive operation is active') from error
        return _archive_voice_locked(receipt_directory)


def _archive_voice_locked(receipt_directory: Path):
    """Archive the live Voice image/config/source identities without stopping it."""
    import datetime
    import tempfile

    receipt_directory = Path(receipt_directory)
    archive_root = VOICE_ARCHIVE_ROOT.resolve(strict=True)
    if receipt_directory.parent.resolve() != archive_root or not receipt_directory.name.startswith('voice-'):
        raise RuntimeError('archive directory must be a direct voice-* child of the canonical archive root')
    if not _archive_root_is_safe(archive_root):
        raise RuntimeError('canonical voice archive root is not protected root-owned storage')
    if receipt_directory.exists() or receipt_directory.is_symlink():
        raise RuntimeError('archive directory already exists; reconcile before retrying')

    container_raw, container = _archive_container(VOICE_CONTAINER)
    if container.get('State', {}).get('Running') is not True:
        raise RuntimeError('canonical userio-voice container is not running')
    process_identity = _archive_process_identity(container)
    container_id = str(container.get('Id', ''))
    image_id = str(container.get('Image', ''))
    if not container_id or not image_id.startswith('sha256:'):
        raise RuntimeError('live voice container identity is incomplete')
    image_raw, image = _archive_image(image_id)
    image_reference = container.get('Config', {}).get('Image')
    if not isinstance(image_reference, str) or not image_reference.startswith(
            (VOICE_IMAGE_REPOSITORY + ':', VOICE_IMAGE_REPOSITORY + '@')):
        raise RuntimeError('live voice container does not use the canonical UserIO Voice image')
    repo_digests = sorted(d for d in image.get('RepoDigests', [])
                          if isinstance(d, str) and d.startswith(VOICE_IMAGE_REPOSITORY + '@sha256:'))
    if not repo_digests:
        raise RuntimeError('live voice image has no immutable registry digest')
    labels = image.get('Config', {}).get('Labels') or container.get('Config', {}).get('Labels') or {}
    revision = labels.get('org.opencontainers.image.revision') if isinstance(labels, dict) else None
    if not isinstance(revision, str) or not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise RuntimeError('live voice image has no source revision label')

    bridge_mount, bridge_source = _archive_mount(container, '/usr/local/lib/agentcall', exact=True)
    bridge_root = _archive_container_view_path(container, bridge_mount.get('Destination'))
    bridge_root_identity = _archive_directory_identity(bridge_root)
    bridge_path = str(PurePosixPath(str(bridge_mount.get('Destination'))) / 'agentcall_realtime_bridge.py')
    bridge_bytes, bridge_identity, bridge_symlinks = _archive_read_container_file(process_identity, bridge_path)
    bridge_hash = _archive_hash(bridge_bytes)

    sdk_mount, sdk_source = _archive_mount(container, '/opt/exmanager-voice/')
    sdk_root = _archive_container_view_path(container, sdk_mount.get('Destination'))
    sdk_root_identity = _archive_directory_identity(sdk_root)
    sdk_candidates = [p for p in sdk_root.rglob('agentcall_secretary_voice.py')
                      if p.is_file() and not p.is_symlink()]
    if len(sdk_candidates) != 1:
        raise RuntimeError('mounted Secretary SDK entrypoint is missing or ambiguous')
    sdk_entry = sdk_candidates[0]
    try:
        sdk_entry.relative_to(sdk_root)
    except ValueError as error:
        raise RuntimeError('mounted Secretary SDK entrypoint escapes its source tree') from error
    sdk_tree, sdk_tree_hash, sdk_tree_bytes, sdk_tree_root_identity = _archive_tree(sdk_root)
    sdk_entry_bytes, sdk_entry_identity = _archive_read_file(sdk_entry)
    sdk_hash = _archive_hash(sdk_entry_bytes)

    config_sources = _archive_config_sources(container)
    config_bytes = {}
    config_identities = {}
    config_mount_views = {}
    for logical, mounted in sorted(config_sources.items()):
        data, identity = _archive_read_file(mounted['path'])
        config_bytes[logical] = data
        config_identities[logical] = identity
        config_mount_views[logical] = {
            'mount_source_name': Path(mounted['mount_source']).name,
            'mount_destination': mounted['mount_destination'],
            'consumer_device': identity['device'],
            'consumer_inode': identity['inode'],
        }
    try:
        redacted_files = {name: _redacted_config(json.loads(data)) for name, data in config_bytes.items()}
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise RuntimeError('mounted Voice config is not valid JSON') from error
    runtime_fields = {key: container.get(key) for key in ('Config', 'HostConfig')}
    runtime_fields['Mounts'] = _archive_canonical_mounts(container)
    runtime_fields['network_names'] = sorted((container.get('NetworkSettings', {}).get('Networks') or {}).keys())
    safe_config = _redacted_config({'runtime': runtime_fields, 'mounted_config': redacted_files})
    config_fingerprint = _archive_hash(json.dumps(safe_config, sort_keys=True, separators=(',', ':')).encode())

    rollback_ids_raw = _archive_docker_text(
        ['ps', '-aq', '--no-trunc', '--filter', f'name=^/{VOICE_ROLLBACK_PREFIX}'], 'rollback container list')
    rollback_names = sorted(set(line.strip() for line in rollback_ids_raw.decode().splitlines() if line.strip()))
    if not rollback_names:
        raise RuntimeError('no retained previous userio-voice container is available for rollback')
    rollback = []
    rollback_raw = {}
    for index, identifier in enumerate(rollback_names):
        raw, old = _archive_container(identifier)
        if old.get('State', {}).get('Running') is True:
            raise RuntimeError('previous userio-voice rollback container is unexpectedly running')
        old_image_id = str(old.get('Image', ''))
        if not old_image_id.startswith('sha256:'):
            raise RuntimeError('rollback voice image identity is incomplete')
        old_image_raw, old_image = _archive_image(old_image_id)
        rollback_raw[f'rollback/container-{index}.json'] = raw
        rollback_raw[f'rollback/image-{index}.json'] = old_image_raw
        old_digests = sorted(d for d in old_image.get('RepoDigests', []) if isinstance(d, str) and '@sha256:' in d)
        rollback.append({'container_name': old.get('Name', '').lstrip('/'), 'container_id': old.get('Id'),
                         'image': old.get('Config', {}).get('Image'), 'image_id': old_image_id,
                         'repo_digests': old_digests, 'state': old.get('State', {}).get('Status')})

    stamp = datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%dT%H%M%SZ')
    temporary = Path(tempfile.mkdtemp(prefix='.voice-archive-', dir=archive_root))
    os.chmod(temporary, 0o700)
    os.chown(temporary, 0, 0)
    try:
        file_hashes = {}
        file_hashes['container-inspect.json'] = _archive_write(temporary, 'container-inspect.json', container_raw)
        file_hashes['image-inspect.json'] = _archive_write(temporary, 'image-inspect.json', image_raw)
        file_hashes['sdk-tree.json'] = _archive_write_json(temporary, 'sdk-tree.json', sdk_tree)
        for relative, raw in sorted(rollback_raw.items()):
            file_hashes[relative] = _archive_write(temporary, relative, raw)
        for logical, raw in sorted(config_bytes.items()):
            file_hashes['config/' + logical.replace('/', '--')] = _archive_write(
                temporary, 'config/' + logical.replace('/', '--'), raw)

        # Re-read mutable inputs before publishing the completed directory.
        _, current = _archive_container(VOICE_CONTAINER)
        if (current.get('Id') != container_id or current.get('Image') != image_id
                or current.get('State', {}).get('Running') is not True
                or current.get('State', {}).get('Pid') != process_identity['pid']
                or current.get('Config') != container.get('Config')
                or current.get('HostConfig') != container.get('HostConfig')
                or _archive_canonical_mounts(current) != _archive_canonical_mounts(container)):
            raise RuntimeError('live Voice container changed during archive capture')
        if _archive_process_identity(current) != process_identity:
            raise RuntimeError('live Voice process or mount namespace changed during archive capture')
        bridge_now, bridge_identity_now, bridge_symlinks_now = _archive_read_container_file(
            process_identity, bridge_path)
        if (_archive_hash(bridge_now) != bridge_hash or bridge_identity_now != bridge_identity
                or bridge_symlinks_now != bridge_symlinks):
            raise RuntimeError('mounted AgentCall bridge changed during archive capture')
        _, verify_tree_hash, _, verify_sdk_root_identity = _archive_tree(sdk_root)
        sdk_entry_now, sdk_entry_identity_now = _archive_read_file(sdk_entry)
        if (verify_tree_hash != sdk_tree_hash or verify_sdk_root_identity != sdk_tree_root_identity
                or _archive_hash(sdk_entry_now) != sdk_hash or sdk_entry_identity_now != sdk_entry_identity):
            raise RuntimeError('mounted Secretary SDK changed during archive capture')
        for logical, mounted in config_sources.items():
            config_now, identity_now = _archive_read_file(mounted['path'])
            if (_archive_hash(config_now) != _archive_hash(config_bytes[logical])
                    or identity_now != config_identities[logical]):
                raise RuntimeError('mounted Voice config changed during archive capture')

        manifest = {
            'schema': 'userio-voice-archive/v1',
            'status': 'archive_only',
            'captured_at': datetime.datetime.now(datetime.timezone.utc).isoformat(),
            'container': {'name': VOICE_CONTAINER, 'id': container_id, 'state': 'running'},
            'image': {'reference': container.get('Config', {}).get('Image'), 'image_id': image_id,
                      'immutable_repo_digests': repo_digests, 'revision': revision},
            'container_process': process_identity,
            'bridge': {'mount_source_name': bridge_source.name, 'mount_destination': bridge_mount.get('Destination'),
                       'consumer_device': bridge_identity['device'], 'consumer_inode': bridge_identity['inode'],
                       'file': 'agentcall_realtime_bridge.py',
                       'resolved_container_path': bridge_identity['resolved_container_path'],
                       'symlinks': bridge_symlinks, 'sha256': bridge_hash},
            'secretary_sdk': {'mount_source_name': sdk_source.name, 'mount_destination': sdk_mount.get('Destination'),
                              'consumer_device': sdk_root_identity['device'], 'consumer_inode': sdk_root_identity['inode'],
                              'entrypoint': sdk_entry.relative_to(sdk_root).as_posix(), 'entrypoint_sha256': sdk_hash,
                              'tree_sha256': sdk_tree_hash, 'tree_files': len(sdk_tree), 'tree_bytes': sdk_tree_bytes},
            'effective_config': {'redacted_fingerprint_sha256': config_fingerprint,
                                 'captured_files': sorted(config_bytes),
                                 'mount_views': config_mount_views,
                                 'secret_values_stored_only_in_root_snapshot': True},
            'rollback': rollback,
            'snapshot_files_sha256': file_hashes,
        }
        manifest_sha = _archive_write_json(temporary, 'manifest.json', manifest)
        receipt = {'status': 'archived_only', 'archive': str(receipt_directory), 'container_id': container_id,
                   'image_id': image_id, 'image_digest': repo_digests[0], 'source_revision': revision,
                   'bridge_sha256': bridge_hash, 'sdk_entrypoint_sha256': sdk_hash,
                   'config_fingerprint_sha256': config_fingerprint, 'rollback_container_ids': [r['container_id'] for r in rollback],
                   'manifest_sha256': manifest_sha, 'no_runtime_changes': True}
        receipt_sha = _archive_write_json(temporary, 'receipt.json', receipt)
        file_hashes['manifest.json'] = manifest_sha
        file_hashes['receipt.json'] = receipt_sha
        sums = ''.join(f'{digest}  {name}\n' for name, digest in sorted(file_hashes.items())).encode()
        sums_sha = _archive_write(temporary, 'SHA256SUMS', sums)
        for relative, expected_hash in file_hashes.items():
            if not _archive_verify_file(temporary / relative, expected_hash):
                raise RuntimeError('archive snapshot readback hash mismatch')
        for path in temporary.rglob('*'):
            expected_mode = 0o700 if path.is_dir() else 0o600
            if not _archive_has_owner_mode(path, expected_mode):
                raise RuntimeError('archive snapshot is not root-only')
        if receipt_directory.exists() or receipt_directory.is_symlink():
            raise RuntimeError('archive destination appeared during capture')
        _archive_rename_noreplace(temporary, receipt_directory)
        directory = os.open(archive_root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
        os.chmod(receipt_directory, 0o700)
        if not _archive_has_owner_mode(receipt_directory, 0o700):
            raise RuntimeError('archive ownership is not root:root')
        for relative in [*file_hashes, 'manifest.json', 'receipt.json', 'SHA256SUMS']:
            if not _archive_has_owner_mode(receipt_directory / relative, 0o600):
                raise RuntimeError('archive file permissions or ownership are not root-only')
        return dict(receipt, archive=str(receipt_directory), sums_sha256=sums_sha)
    except BaseException:
        if temporary.exists():
            shutil.rmtree(temporary)
        raise


def _backend_listeners(container_id):
    """Snapshot TCP listeners owned by the running host-network container."""
    rows = output(['docker', 'top', container_id, '-eo', 'pid']).splitlines()[1:]
    pids = {int(row.strip()) for row in rows if row.strip()}
    if not pids:
        raise RuntimeError('backend listener discovery found no processes')
    lines = output(['ss', '-H', '-ltnp']).splitlines()
    listeners = set()
    for line in lines:
        fields = line.split()
        if len(fields) < 4:
            raise RuntimeError('backend listener discovery received malformed socket data')
        owners = {int(pid) for pid in re.findall(r'pid=(\d+)', line)}
        if not owners.intersection(pids):
            continue
        address, port = fields[3].rsplit(':', 1)
        address = address.strip('[]')
        if address == '*':
            address = '::'
        listeners.add((address, int(port)))
    if not listeners:
        raise RuntimeError('backend listener discovery found no TCP listeners')
    return sorted(listeners)


def _stop_backend_for_replacement(api, listeners, *, timeout=90):
    """Stop, wait for precisely the old TCP endpoints, then remove the old container."""
    api('POST', 'containers/userio-backend/stop?t=40')
    deadline = time.monotonic() + timeout
    while True:
        busy = []
        for address, port in listeners:
            family = socket.AF_INET6 if ':' in address else socket.AF_INET
            try:
                with socket.socket(family, socket.SOCK_STREAM) as probe:
                    if family == socket.AF_INET6:
                        probe.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
                    probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                    probe.bind((address, port))
            except OSError as error:
                if error.errno != errno.EADDRINUSE:
                    raise
                busy.append((address, port))
        if not busy:
            break
        if time.monotonic() >= deadline:
            raise RuntimeError('backend listener remains busy after stop: ' + repr(busy))
        time.sleep(min(0.25, max(0, deadline - time.monotonic())))
    api('DELETE', 'containers/userio-backend')


def validate_receipt_rollback(baseline, receipt, current, previous_image):
    old = baseline['backend']
    if (receipt.get('status') != 'installed' or current.get('Id') != receipt.get('container_id')
            or current.get('Image') != receipt.get('image_id')
            or old.get('Image') != receipt.get('previous_image_id')
            or old.get('Image') != previous_image
            or current.get('State', {}).get('Status') not in {'running', 'exited'}):
        raise RuntimeError('rollback receipt identity conflict')
    return old


def _rollback_lookup_container(name):
    import http.client
    class DockerConnection(http.client.HTTPConnection):
        def connect(self):
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            self.sock.connect('/var/run/docker.sock')
    connection = DockerConnection('localhost', timeout=30)
    connection.request('GET', '/v1.55/containers/' + name + '/json')
    response = connection.getresponse()
    data = response.read()
    connection.close()
    if response.status == 404:
        return None
    if response.status != 200:
        raise RuntimeError(f'rollback container inspection failed: Docker {response.status}')
    return json.loads(data)


def _rollback_current_container():
    return _rollback_lookup_container('userio-backend')


def rollback_completed_backend(*, receipt_directory, outcome_directory, expected_container, inspect_only=False):
    """Restore only the recorded pre-release backend; preserve all data volumes."""
    import fcntl
    import tempfile
    import urllib.request
    if os.getuid() != 0:
        raise RuntimeError('backend rollback requires root')
    with open(BACKEND_RELEASE_LOCK, 'r' if inspect_only else 'a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError('another routine backend replacement is active') from error
        if not inspect_only:
            assert_idle()
        root = ROLLBACK_BACKUP_ROOT.resolve(strict=True)
        if receipt_directory.is_symlink() or outcome_directory.is_symlink():
            raise RuntimeError('rollback receipt path is unsafe')
        try:
            source = receipt_directory.resolve(strict=True)
        except FileNotFoundError:
            raise RuntimeError('rollback receipt missing') from None
        outcome = outcome_directory.resolve(strict=False)
        if source == root or not source.is_relative_to(root) or outcome == root or not outcome.is_relative_to(root) or outcome == source:
            raise RuntimeError('rollback receipt path is unsafe')
        info = source.stat()
        if info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise RuntimeError('rollback receipt directory is unsafe')
        documents = {}
        for name in ('baseline.json', 'compose.host.json', 'intent.json', 'candidate.json', 'receipt.json'):
            p = source / name
            if p.is_symlink() or not p.is_file():
                raise RuntimeError('rollback receipt artifact missing')
            metadata = p.stat()
            if metadata.st_uid != os.geteuid() or stat.S_IMODE(metadata.st_mode) != 0o600:
                raise RuntimeError('rollback receipt artifact is unsafe')
            documents[name] = p.read_bytes()
        baseline = json.loads(documents['baseline.json'])
        intent = json.loads(documents['intent.json'])
        candidate = json.loads(documents['candidate.json'])
        receipt = json.loads(documents['receipt.json'])
        if not re.fullmatch(r'[a-f0-9]{64}', expected_container) or receipt.get('container_id') != expected_container:
            raise RuntimeError('rollback receipt identity conflict')
        if receipt.get('revision') != intent.get('revision') or receipt.get('image_id') != intent.get('image_id') or candidate.get('Id') != expected_container or candidate.get('Image') != receipt.get('image_id'):
            raise RuntimeError('rollback receipt identity conflict')
        old = baseline['backend']
        if receipt.get('previous_image_id') != old.get('Image') or receipt.get('status') != 'installed':
            raise RuntimeError('rollback receipt identity conflict')
        expected_candidate_config = _backend_replacement_config(old['Config'], image=receipt['image'], revision=receipt['revision'])
        def normalized_host(value):
            value = dict(value)
            if value.get('OomKillDisable') is None:
                value['OomKillDisable'] = False
            return value
        if (candidate.get('Config') != expected_candidate_config
                or normalized_host(candidate.get('HostConfig') or {}) != normalized_host(old['HostConfig'])
                or sorted(candidate.get('Mounts') or [], key=lambda item: item['Destination']) != sorted(old.get('Mounts') or [], key=lambda item: item['Destination'])):
            raise RuntimeError('rollback baseline provenance conflict')
        original_configured = json.loads(documents['compose.host.json'])
        compose_image = original_configured.get('services', {}).get('backend', {}).get('image')
        if not isinstance(compose_image, str) or not compose_image or _archive_image(compose_image)[1].get('Id') != receipt['previous_image_id']:
            raise RuntimeError('rollback compose provenance conflict')
        original_configured['services']['backend']['image'] = receipt['image']
        if hashlib.sha256(json.dumps(original_configured, indent=2).encode()).hexdigest() != receipt.get('compose_sha256'):
            raise RuntimeError('rollback compose provenance conflict')
        evidence = {name: hashlib.sha256(value).hexdigest() for name, value in documents.items()}
        previous = _archive_image(old['Config']['Image'])[1]['Id']
        source_hash = hashlib.sha256(documents['receipt.json']).hexdigest()
        resume = outcome.exists()
        recovery_intent = None
        if resume:
            intent_path = outcome / 'intent.json'
            if outcome.stat().st_uid != os.geteuid() or stat.S_IMODE(outcome.stat().st_mode) != 0o700 or intent_path.is_symlink() or not intent_path.is_file():
                raise RuntimeError('rollback outcome requires reconciliation')
            intent_info = intent_path.stat()
            if intent_info.st_uid != os.geteuid() or stat.S_IMODE(intent_info.st_mode) != 0o600:
                raise RuntimeError('rollback outcome is unsafe')
            recovery_intent = json.loads(intent_path.read_text())
            if (recovery_intent.get('source_receipt_sha256') != source_hash
                    or recovery_intent.get('candidate_id') != expected_container
                    or recovery_intent.get('previous_image') != old['Image']
                    or recovery_intent.get('evidence') != evidence
                    or not re.fullmatch(r'[a-f0-9]{32}', recovery_intent.get('operation_id', ''))):
                raise RuntimeError('rollback intent evidence conflict')
        current = _rollback_current_container()
        if current is None and not resume:
            raise RuntimeError('rollback candidate missing')
        if outcome.exists() and (outcome / 'receipt.json').exists():
            result_path = outcome / 'receipt.json'
            if not result_path.is_file() or result_path.is_symlink():
                raise RuntimeError('rollback outcome requires reconciliation')
            result_info = result_path.stat()
            if outcome.stat().st_uid != os.geteuid() or stat.S_IMODE(outcome.stat().st_mode) != 0o700 or result_info.st_uid != os.geteuid() or stat.S_IMODE(result_info.st_mode) != 0o600:
                raise RuntimeError('rollback outcome is unsafe')
            result = json.loads(result_path.read_text())
            if (result.get('status') != 'restored' or result.get('source_receipt_sha256') != hashlib.sha256(documents['receipt.json']).hexdigest()
                    or current.get('Id') != result.get('container_id') or current.get('Image') != old['Image']
                    or not current.get('State', {}).get('Running') or (CONFIG / 'compose.host.json').read_bytes() != documents['compose.host.json']):
                raise RuntimeError('rollback outcome identity conflict')
        if not resume:
            validate_receipt_rollback(baseline, receipt, current, previous)
            if current.get('State', {}).get('Status') != 'exited':
                raise RuntimeError('rollback candidate must be exited')
            if (current.get('Config') != candidate.get('Config') or current.get('HostConfig') != candidate.get('HostConfig')
                    or current.get('Mounts') != candidate.get('Mounts')):
                raise RuntimeError('rollback candidate configuration changed')
            if inspect_only:
                return {'status': 'no_intent', 'candidate_id': expected_container,
                        'canonical_status': current.get('State', {}).get('Status')}
        if (intent.get('expected_container') != old.get('Id') or baseline.get('image_id') != receipt.get('image_id')
                or candidate.get('Image') != receipt.get('image_id')):
            raise RuntimeError('rollback receipt provenance conflict')
        configured = json.loads(documents['compose.host.json'])
        configured.setdefault('services', {}).setdefault('backend', {})['image'] = receipt['image']
        expected_compose = json.dumps(configured, indent=2).encode()
        compose_now = (CONFIG / 'compose.host.json').read_bytes()
        if compose_now != expected_compose and not (resume and compose_now == documents['compose.host.json']):
            raise RuntimeError('rollback compose changed')
        for name, saved in baseline['others'].items():
            now = _archive_container(name)[1]
            if any(now.get(k) != saved.get(k) for k in ('Id', 'Image', 'Config', 'HostConfig')):
                raise RuntimeError('rollback unrelated container changed')
        parked = 'userio-backend-failed-' + expected_container[:12]
        pending_rename = resume and current is not None and current.get('Id') == expected_container
        if pending_rename:
            validate_receipt_rollback(baseline, receipt, current, previous)
            if current.get('State', {}).get('Status') != 'exited' or any(current.get(k) != candidate.get(k) for k in ('Config', 'HostConfig', 'Mounts')):
                raise RuntimeError('rollback candidate configuration changed')
            if _rollback_lookup_container(parked) is not None:
                raise RuntimeError('rollback parked identity conflict')
        if resume and not pending_rename:
            parked_info = _archive_container(parked)[1]
            if (parked_info.get('Id') != expected_container or parked_info.get('Image') != receipt['image_id']
                    or parked_info.get('State', {}).get('Status') != 'exited'
                    or any(parked_info.get(k) != candidate.get(k) for k in ('Config', 'HostConfig', 'Mounts'))):
                raise RuntimeError('rollback preserved candidate identity conflict')
            if (parked_info.get('HostConfig', {}).get('RestartPolicy') or {}).get('Name', 'no') != 'no':
                raise RuntimeError('rollback preserved candidate may restart')
        else:
            assert_idle()
            if _archive_container('userio-backend')[1] != current:
                raise RuntimeError('rollback candidate changed after idle check')
            if (current.get('HostConfig', {}).get('RestartPolicy') or {}).get('Name', 'no') != 'no':
                raise RuntimeError('rollback preserved candidate may restart')
        process_config = json.loads((CONFIG / 'processes.json').read_text())
        wait_timeout = release_readiness_budget(process_config)
        processes = process_config['processes']
        ports = []
        for item in processes:
            environment = item.get('environment', item.get('env', {}))
            port = environment.get('PORT')
            if port:
                ports.append(int(port))
        if len(ports) != len(set(ports)):
            raise RuntimeError('rollback worker ports conflict')
        if _archive_image(old['Config']['Image'])[1]['Id'] != old['Image']:
            raise RuntimeError('rollback image changed')
        if not resume:
            outcome.mkdir(mode=0o700, parents=False, exist_ok=False)
            recovery_intent = {'source_receipt_sha256': source_hash, 'candidate_id': expected_container,
                               'previous_image': old['Image'], 'operation_id': uuid.uuid4().hex, 'evidence': evidence}
            private_json(outcome / 'intent.json', recovery_intent)
        if not resume or pending_rename:
            if inspect_only:
                return {'status': 'interrupted', 'candidate_id': expected_container, 'canonical_status': 'exited'}
            assert_idle()
            if _rollback_current_container() != current:
                raise RuntimeError('rollback candidate changed after idle check')
            command(['docker', 'rename', expected_container, parked], capture_output=True)
            current = None
        expected_config = dict(old['Config'])
        expected_config['Labels'] = dict(expected_config.get('Labels') or {}, **{'userio.rollback.operation': recovery_intent['operation_id']})
        body = dict(expected_config, HostConfig=old['HostConfig'])
        if inspect_only and current is None:
            return {'status': 'interrupted', 'candidate_id': expected_container, 'canonical_status': 'absent'}
        import http.client
        class DockerConnection(http.client.HTTPConnection):
            def connect(self):
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.sock.connect('/var/run/docker.sock')
        if current is None:
            assert_idle()
            with socket.socket() as probe:
                probe.bind(('127.0.0.1', BACKEND_WHATSAPP_PORT))
            conn = DockerConnection('localhost', timeout=90)
            conn.request('POST', '/v1.55/containers/create?name=userio-backend', json.dumps(body), {'Content-Type': 'application/json'})
            response = conn.getresponse()
            data = response.read()
            conn.close()
            if response.status >= 300:
                raise RuntimeError(f'rollback create failed: Docker {response.status}; reconcile intent')
            new_id = json.loads(data)['Id']
            restored = _archive_container('userio-backend')[1]
            if restored.get('Id') != new_id:
                raise RuntimeError('rollback created identity mismatch')
        else:
            restored = current
            new_id = restored['Id']
        if restored['Image'] != old['Image'] or restored['Config'] != expected_config or restored['HostConfig'] != old['HostConfig'] or restored['Mounts'] != old['Mounts']:
            raise RuntimeError('rollback restored configuration mismatch; reconcile intent')
        if _archive_container(parked)[1].get('State', {}).get('Status') != 'exited':
            raise RuntimeError('rollback preserved candidate changed; reconcile intent')
        status = restored.get('State', {}).get('Status')
        if inspect_only and status != 'running':
            return {'status': 'interrupted', 'candidate_id': expected_container, 'canonical_status': status}
        if status == 'created':
            assert_idle()
            if _archive_container('userio-backend')[1] != restored:
                raise RuntimeError('rollback restored identity changed')
            with socket.socket() as probe:
                probe.bind(('127.0.0.1', BACKEND_WHATSAPP_PORT))
            command(['docker', 'start', new_id], capture_output=True)
        elif status != 'running':
            raise RuntimeError('rollback restored state unknown')
        def restored_running():
            observed = _rollback_current_container()
            return bool(observed and observed.get('Id') == new_id and observed.get('State', {}).get('Running'))
        wait_backend_health(wait_timeout, restored_running, 'rollback health unavailable; reconcile intent')
        telegram = next(p for p in processes if p['name'] == 'telegram')
        environment = telegram.get('environment', telegram.get('env', {}))
        request = urllib.request.Request('http://127.0.0.1:18093/v1/accounts', headers={'Authorization': 'Bearer ' + environment['USERIO_API_TOKEN']})
        with urllib.request.urlopen(request, timeout=20) as response:
            value = json.load(response)
        rows = value['accounts'] if isinstance(value, dict) else value
        if sorted(row['id'] for row in rows) != sorted(baseline['account_ids']):
            raise RuntimeError('rollback account identity mismatch; reconcile intent')
        if inspect_only:
            return {'status': 'verified_running', 'candidate_id': expected_container, 'container_id': new_id}
        if (outcome / 'receipt.json').exists():
            return result
        descriptor, temporary = tempfile.mkstemp(prefix='.compose.rollback-', dir=CONFIG)
        try:
            os.fchmod(descriptor, 0o600)
            with os.fdopen(descriptor, 'wb') as stream:
                stream.write(documents['compose.host.json'])
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temporary, CONFIG / 'compose.host.json')
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)
        result = {'status': 'restored', 'source_receipt_sha256': hashlib.sha256(documents['receipt.json']).hexdigest(),
                  'container_id': new_id, 'image_id': old['Image'], 'preserved_candidate': parked}
        private_json(outcome / 'receipt.json', result)
        return result


def _docker_error_category(method, route, status, data):
    if method != 'DELETE' or route.split('?')[0] != 'containers/userio-backend' or status != 409:
        return ''
    try:
        message = json.loads(data).get('message', '').lower()
    except (ValueError, AttributeError):
        return 'conflict_unspecified'
    if 'removal of container' in message and 'already in progress' in message:
        return 'removal_in_progress'
    if 'running container' in message:
        return 'container_running'
    return 'conflict_unspecified'


def _observe_whatsapp_bind(receipt_directory, container_id='userio-backend'):
    """Best-effort later host sample, never an assertion about the bind-time owner."""
    import datetime
    import re
    try:
        destination = receipt_directory / 'whatsapp-bind-observation.json'
        if destination.exists():
            return True
        logs = subprocess.run(['docker', 'logs', '--tail', '100', container_id], capture_output=True, text=True, timeout=1)
        records = []
        for line in (logs.stdout + '\n' + logs.stderr).splitlines():
            try:
                item = json.loads(line)
                if item.get('event') == 'userio_whatsapp_bind_failure' and item.get('port') == 18096:
                    records.append(item)
            except (ValueError, AttributeError):
                continue
        if not records:
            return False
        event = records[0]
        report = {'phase': 'later_host_sample', 'port': 18096, 'timestamp': datetime.datetime.now(datetime.timezone.utc).isoformat(),
                  'bind_timestamp': event.get('timestamp') if isinstance(event.get('timestamp'), str) and re.fullmatch(r'[0-9TZ:.-]{20,30}', event['timestamp']) else 'unknown',
                  'owner': 'unknown'}
        try:
            result = subprocess.run(['ss', '-H', '-ltnp', 'sport = :18096'], capture_output=True, text=True, timeout=1, check=True)
            sockets = set(re.findall(r'pid=(\d+),fd=(\d+)', result.stdout))
            if len(sockets) == 1:
                pid, fd = map(int, next(iter(sockets)))
                inode = os.readlink(f'/proc/{pid}/fd/{fd}')
                if not re.fullmatch(r'socket:\[\d+\]', inode):
                    raise ValueError('socket unavailable')
                stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
                parent_pid = int(stat[1])
                parent = Path(f'/proc/{parent_pid}/stat').read_text().rsplit(')', 1)[1].split()
                again = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
                second = subprocess.run(['ss', '-H', '-ltnp', 'sport = :18096'], capture_output=True, text=True, timeout=1, check=True)
                parent_again = Path(f'/proc/{parent_pid}/stat').read_text().rsplit(')', 1)[1].split()
                if (stat[19] == again[19] and stat[1] == again[1] and parent[19] == parent_again[19]
                        and os.readlink(f'/proc/{pid}/fd/{fd}') == inode
                        and set(re.findall(r'pid=(\d+),fd=(\d+)', second.stdout)) == sockets):
                    report['owner'] = {'pid': pid, 'parent_pid': parent_pid, 'start_ticks': int(stat[19]),
                                       'parent_start_ticks': int(parent[19])}
        except (OSError, ValueError, IndexError, subprocess.SubprocessError):
            pass
        private_json(destination, report)
        return True
    except Exception:
        return False


def _replace_backend_locked(*, image: str, revision: str, expected_container: str, receipt_directory: Path):
    """Routine replacement of the canonical backend; never replay migration cutover."""
    import http.client
    import socket
    import tempfile
    import urllib.parse
    import urllib.request

    class DockerConnection(http.client.HTTPConnection):
        def connect(self):
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            self.sock.connect('/var/run/docker.sock')

    def api(method, route, body=None):
        connection = DockerConnection('localhost', timeout=90)
        connection.request(method, '/v1.55/' + route,
                           body=None if body is None else json.dumps(body),
                           headers={'Content-Type': 'application/json'})
        response = connection.getresponse()
        data = response.read()
        connection.close()
        if response.status >= 300 and not (response.status == 304 and method == 'POST' and route.split('?')[0].endswith(('/start', '/stop'))):
            # Docker error payloads can contain configuration: keep them private.
            category = _docker_error_category(method, route, response.status, data)
            raise RuntimeError(f'Docker {method} {route.split("?")[0]} returned {response.status}' + (f' ({category})' if category else ''))
        return json.loads(data) if data else None

    def save(path, value):
        private_json(path, value)
        with open(path, 'rb') as stream:
            os.fsync(stream.fileno())
        directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)

    def inspect(name):
        return api('GET', 'containers/' + name + '/json')

    def normalized_host(value):
        value = dict(value)
        if value.get('OomKillDisable') is None:
            value['OomKillDisable'] = False
        return value

    def atomic_config(data):
        descriptor, temporary = tempfile.mkstemp(prefix='.compose.backend-', dir=CONFIG)
        try:
            os.fchmod(descriptor, 0o600)
            with os.fdopen(descriptor, 'wb') as stream:
                stream.write(data)
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temporary, CONFIG / 'compose.host.json')
            directory = os.open(CONFIG, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)

    def health():
        wait_backend_health(wait_timeout, lambda: inspect('userio-backend')['State']['Running'],
                            'backend supervisor readiness failed')

    def accounts():
        processes = json.loads((CONFIG / 'processes.json').read_text())['processes']
        telegram = next(p for p in processes if p['name'] == 'telegram')
        environment = telegram.get('environment', telegram.get('env', {}))
        request = urllib.request.Request('http://127.0.0.1:18093/v1/accounts',
            headers={'Authorization': 'Bearer ' + environment['USERIO_API_TOKEN']})
        with urllib.request.urlopen(request, timeout=20) as response:
            value = json.load(response)
        rows = value['accounts'] if isinstance(value, dict) else value
        return sorted(row['id'] for row in rows)

    if os.getuid() != 0:
        raise RuntimeError('replace-backend requires root')
    wait_timeout = release_readiness_budget(json.loads((CONFIG / 'processes.json').read_text()))
    full_revision = output(repo_git_argv(ROOT, 'rev-parse', revision))
    command(repo_git_argv(ROOT, 'merge-base', '--is-ancestor', full_revision, 'origin/main'))
    image_id = api('GET', 'images/' + urllib.parse.quote(image, safe='') + '/json')['Id']
    receipt_file = receipt_directory / 'receipt.json'
    if receipt_file.exists():
        previous = json.loads(receipt_file.read_text())
        current = inspect('userio-backend')
        if (previous.get('status') == 'installed' and previous.get('revision') == full_revision
                and previous.get('image_id') == image_id and current['Id'] == previous.get('container_id')
                and current['State']['Running'] and hashlib.sha256((CONFIG / 'compose.host.json').read_bytes()).hexdigest() == previous.get('compose_sha256')):
            health()
            print(json.dumps(previous))
            return
        raise RuntimeError('release receipt already exists; reconcile before another replacement')
    if receipt_directory.exists():
        raise RuntimeError('release directory already exists; reconcile incomplete intent')
    process_config = json.loads((CONFIG / 'processes.json').read_text())['processes']
    _verify_telegram_processes(process_config)
    for worker in process_config:
        if worker.get('name') == 'telegram':
            environment = worker.get('environment', {})
            journal = environment.get('USERIO_CONNECTOR_REACT_JOURNAL_DIR')
            if journal != '/var/lib/universal-userio/telegram-rust/reaction-journal' or any(k.startswith('USERIO_TEST_') for k in environment):
                raise RuntimeError('invalid Telegram journal configuration')
            _verify_reaction_journal(journal, worker.get('uid', 0))
    paths = BACKEND_SOURCE_HASH_PATHS
    expected_hashes = {}
    for path in paths:
        pinned = subprocess.check_output(repo_git_argv(ROOT, 'show', full_revision + ':' + path))
        if pinned != subprocess.check_output(repo_git_argv(ROOT, 'show', 'origin/main:' + path)):
            raise RuntimeError('candidate source changed since pin: ' + path)
        destination = backend_source_target(path)
        expected_hashes[destination] = hashlib.sha256(pinned).hexdigest()
    code = ('import pathlib,hashlib,json,os; candidate={"rust_executable":os.access("/usr/local/bin/userio-telegram-grammers",os.X_OK),'
            '"legacy_telegram":pathlib.Path("/opt/userio-telegram-qr").exists(),"release":json.loads(pathlib.Path('
            '"/opt/universal-userio/.userio-release.json").read_text()),"hashes":{p:hashlib.sha256('
            'pathlib.Path(p).read_bytes()).hexdigest() for p in ' + repr(list(expected_hashes)) + '}}')
    if NATIVE_CORE_PACKAGING_MARKER in paths:
        code += ';import runpy;candidate.update(runpy.run_path(' + repr(backend_source_target(NATIVE_CORE_PACKAGING_MARKER)) + ')["check"]())'
    if NATIVE_SERVER_PACKAGING_MARKER in paths:
        code += ';import runpy;candidate.update(runpy.run_path(' + repr(backend_source_target(NATIVE_SERVER_PACKAGING_MARKER)) + ')["check"]())'
    code += ';print(json.dumps(candidate))'
    candidate = json.loads(output(['docker', 'run', '--rm', '--network', 'none', '--entrypoint',
                                  'python', image_id, '-c', code]))
    _verify_telegram_candidate(candidate)
    if NATIVE_CORE_PACKAGING_MARKER in paths and not re.fullmatch(r'[a-f0-9]{64}', str(candidate.get('native_core_abi3_sha256', ''))):
        raise RuntimeError('candidate native core artifact proof missing')
    if NATIVE_SERVER_PACKAGING_MARKER in paths and not re.fullmatch(r'[a-f0-9]{64}', str(candidate.get('native_server_sha256', ''))):
        raise RuntimeError('candidate inactive native executable proof missing')
    if candidate['release']['commit'] != full_revision or candidate['hashes'] != expected_hashes:
        raise RuntimeError('candidate provenance differs from pinned published source')
    old = inspect('userio-backend')
    if old['Id'] != expected_container or not old['State']['Running']:
        raise RuntimeError('canonical backend baseline changed')
    if not any(m.get('Destination') == '/var/lib/universal-userio' and m.get('RW') is True for m in old.get('Mounts', [])):
        raise RuntimeError('Telegram journal persistent mount is unavailable or read-only')
    if old['HostConfig']['NetworkMode'] != 'host' or old['HostConfig'].get('AutoRemove'):
        raise RuntimeError('unsupported backend network or auto-remove configuration')
    if api('GET', 'images/' + urllib.parse.quote(old['Config']['Image'], safe='') + '/json')['Id'] != old['Image']:
        raise RuntimeError('rollback image tag no longer resolves to baseline image')
    others = {name: inspect(name) for name in ('userio-frontend', 'userio-voice')}
    original = (CONFIG / 'compose.host.json').read_bytes()
    configured = json.loads(original)
    account_ids = accounts()
    health()
    assert_idle()
    listeners = _backend_listeners(old['Id'])
    receipt_directory.mkdir(parents=True, mode=0o700, exist_ok=False)
    save(receipt_directory / 'baseline.json', {'backend': old, 'others': others,
        'account_ids': account_ids, 'candidate': candidate, 'image_id': image_id,
        'allowed_normalizations': {'HostConfig.OomKillDisable': [None, False]}})
    descriptor = os.open(receipt_directory / 'compose.host.json', os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, 'wb') as stream:
        stream.write(original)
        stream.flush()
        os.fsync(stream.fileno())
    save(receipt_directory / 'intent.json', {'revision': full_revision, 'image_id': image_id,
        'expected_container': expected_container, 'started_at': time.time()})
    if inspect('userio-backend')['Id'] != old['Id'] or (CONFIG / 'compose.host.json').read_bytes() != original:
        raise RuntimeError('baseline changed after preflight; no replacement attempted')
    removed = False
    try:
        _stop_backend_for_replacement(api, listeners)
        removed = True
        expected_config = _backend_replacement_config(old['Config'], image=image, revision=full_revision)
        body = dict(expected_config, HostConfig=old['HostConfig'])
        api('POST', 'containers/create?name=userio-backend', body)
        now = inspect('userio-backend')
        save(receipt_directory / 'candidate.json', now)
        if now['Image'] != image_id or normalized_host(now['HostConfig']) != normalized_host(old['HostConfig']):
            raise RuntimeError('replacement image or HostConfig changed')
        if sorted(now['Mounts'], key=lambda mount: mount['Destination']) != sorted(old['Mounts'], key=lambda mount: mount['Destination']):
            raise RuntimeError('replacement mounts changed')
        if now['Config'] != expected_config:
            raise RuntimeError('replacement Config/Env changed')
        api('POST', 'containers/userio-backend/start')
        health()
        if accounts() != account_ids:
            raise RuntimeError('backend account identities changed')
        for name, baseline in others.items():
            if inspect(name) != baseline:
                # State timestamps/counters may evolve; configuration and identity may not.
                current = inspect(name)
                if any(current[key] != baseline[key] for key in ('Id', 'Image', 'Config', 'HostConfig')):
                    raise RuntimeError('unrelated container configuration changed: ' + name)
        configured.setdefault('services', {}).setdefault('backend', {})['image'] = image
        installed_config = json.dumps(configured, indent=2).encode()
        atomic_config(installed_config)
        receipt = {'status': 'installed', 'revision': full_revision, 'image': image,
            'image_id': image_id, 'container_id': now['Id'], 'previous_image_id': old['Image'],
            'compose_sha256': hashlib.sha256(installed_config).hexdigest(),
            'supervisor_healthy': True, 'account_ids_unchanged': True,
            'frontend_voice_configuration_unchanged': True, 'backup': str(receipt_directory)}
        save(receipt_file, receipt)
        print(json.dumps(receipt))
    except BaseException as error:
        # Never restore databases: preserve every delivery/session written during the attempt.
        if removed:
            try:
                api('GET', 'containers/userio-backend/json')
            except RuntimeError as missing:
                if not str(missing).endswith('returned 404'):
                    raise
            else:
                if 'now' in locals() and now.get('Id'):
                    try:
                        _observe_whatsapp_bind(receipt_directory, now['Id'])
                    except Exception:
                        pass
                api('POST', 'containers/userio-backend/stop?t=20')
                api('DELETE', 'containers/userio-backend')
            if api('GET', 'images/' + urllib.parse.quote(old['Config']['Image'], safe='') + '/json')['Id'] != old['Image']:
                raise RuntimeError('rollback image tag changed; protected baseline retained') from error
            api('POST', 'containers/create?name=userio-backend', dict(old['Config'], HostConfig=old['HostConfig']))
        api('POST', 'containers/userio-backend/start')
        atomic_config(original)
        health()
        if accounts() != account_ids:
            raise RuntimeError('rollback API account readback differs; protected baseline retained') from error
        save(receipt_file, {'status': 'rolled_back', 'revision': full_revision,
            'previous_image_id': old['Image'], 'error': str(error), 'backup': str(receipt_directory)})
        raise


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=('prepare', 'prepare_voice', 'context', 'cutover', 'rollback', 'finalize', 'replace-backend', 'reconcile-backend', 'rollback-completed-backend', 'archive-voice', 'install-voice', 'native-writer-cutover-plan', 'native-writer-rehearsal', 'native-writer-activate-stage', 'native-writer-publish-stage', 'native-writer-promotion-preflight'))
    parser.add_argument('--portable-voice', action='store_true')
    parser.add_argument('--role', choices=('standby', 'calls-primary'))
    parser.add_argument('--name', default='userio-voice')
    parser.add_argument('--config-dir', default='/etc/userio-voice')
    parser.add_argument('--data-dir', default='/var/lib/userio-voice')
    parser.add_argument('--port', type=int, default=19095)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--image')
    parser.add_argument('--revision')
    parser.add_argument('--expected-container')
    parser.add_argument('--check-primary-handoff', action='store_true')
    parser.add_argument('--receipt-directory', type=Path)
    parser.add_argument('--outcome-directory', type=Path)
    parser.add_argument('--inspect-only', action='store_true')
    parser.add_argument('--dry-run', action='store_true')
    parser.add_argument('--native-binary', type=Path)
    parser.add_argument('--native-binary-manifest', type=Path)
    parser.add_argument('--native-binary-sha256')
    parser.add_argument('--closed-backup', type=Path)
    parser.add_argument('--closed-backup-sha256')
    parser.add_argument('--stage-directory', type=Path)
    parser.add_argument('--stage-evidence-directory', type=Path)
    parser.add_argument('--rehearsal-evidence-directory', type=Path)
    parser.add_argument('--native-image-id')
    parser.add_argument('--stage-publish-receipt-directory', type=Path)
    args = parser.parse_args()
    if args.inspect_only and args.action != 'rollback-completed-backend':
        parser.error('--inspect-only requires rollback-completed-backend')
    if args.check_primary_handoff:
        if args.action != 'install-voice' or args.role != 'calls-primary' or not args.expected_container or args.dry_run:
            parser.error('--check-primary-handoff requires install-voice --role calls-primary --expected-container')
        from voice_container import check_primary_handoff
        print(json.dumps(check_primary_handoff(args.name, args.expected_container), sort_keys=True))
        return
    if args.dry_run and args.action not in ('reconcile-backend', 'native-writer-cutover-plan'):
        parser.error('--dry-run is supported only for reconcile-backend or native-writer-cutover-plan')
    if args.action == 'native-writer-promotion-preflight':
        if os.geteuid()!=0 or not all((args.revision,args.expected_container,args.receipt_directory,args.stage_publish_receipt_directory)):
            parser.error('native-writer-promotion-preflight requires root operator, exact historical baseline and protected candidate receipt')
        if __package__:
            from .native_writer_cutover import plan_from_baseline, read_protected_baseline
            from .native_writer_promotion import verify_promotion_preflight
        else:
            from native_writer_cutover import plan_from_baseline, read_protected_baseline
            from native_writer_promotion import verify_promotion_preflight
        import fcntl
        try:
            with open(BACKEND_RELEASE_LOCK,'a') as lock:
                fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
                plan=plan_from_baseline(read_protected_baseline(args.receipt_directory),
                    expected_container=args.expected_container,target_revision=args.revision)
                result=verify_promotion_preflight(plan,args.stage_publish_receipt_directory,repo=ROOT,git_argv=repo_git_argv)
        except (RuntimeError,OSError) as error:
            parser.error(str(error))
        print(json.dumps(result))
        return
    if args.action == 'native-writer-publish-stage':
        if os.geteuid()!=0:
            parser.error('native-writer-publish-stage requires the existing root release operator')
        if not all((args.revision,args.expected_container,args.receipt_directory,args.native_image_id,
                    args.native_binary_sha256,args.closed_backup,args.closed_backup_sha256,args.stage_directory,
                    args.stage_evidence_directory,args.rehearsal_evidence_directory,args.stage_publish_receipt_directory)):
            parser.error('native-writer-publish-stage requires exact baseline, immutable image/revision, binary/backup digests and protected stage/rehearsal/publication directories')
        if __package__:
            from .native_writer_cutover import plan_from_baseline, read_protected_baseline
            from .native_writer_candidate import publish_native_stage_candidate
        else:
            from native_writer_cutover import plan_from_baseline, read_protected_baseline
            from native_writer_candidate import publish_native_stage_candidate
        import fcntl
        try:
            # Same existing release fence as ordinary backend replacement;
            # only starts a separately isolated stage, never stops/switches roles.
            with open(BACKEND_RELEASE_LOCK,'a') as lock:
                fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
                plan=plan_from_baseline(read_protected_baseline(args.receipt_directory),
                    expected_container=args.expected_container,target_revision=args.revision)
                result=publish_native_stage_candidate(plan,repo=ROOT,git_argv=repo_git_argv,
                    image_id=args.native_image_id,binary_sha256=args.native_binary_sha256,
                    backup=args.closed_backup,backup_sha256=args.closed_backup_sha256,
                    stage_directory=args.stage_directory,evidence_directory=args.stage_evidence_directory,
                    rehearsal_evidence_directory=args.rehearsal_evidence_directory,
                    publish_receipt_directory=args.stage_publish_receipt_directory)
        except (RuntimeError,OSError) as error:
            parser.error(str(error))
        print(json.dumps(result))
        return
    if args.action in ('native-writer-rehearsal', 'native-writer-activate-stage'):
        if not all((args.revision, args.expected_container, args.receipt_directory,
                    args.native_binary, args.native_binary_manifest, args.native_binary_sha256,
                    args.closed_backup, args.closed_backup_sha256, args.stage_directory, args.stage_evidence_directory)):
            parser.error('staged writer operator requires the protected baseline, target revision, exact binary/manifest/digest, closed backup/digest and separate private stage/evidence directories')
        if args.action == 'native-writer-activate-stage' and not args.rehearsal_evidence_directory:
            parser.error('native-writer-activate-stage requires exact prior rehearsal evidence')
        if __package__:
            from .native_writer_cutover import plan_from_baseline, read_protected_baseline, run_staged_writer_rehearsal, activate_staged_writer_from_rehearsal
        else:
            from native_writer_cutover import plan_from_baseline, read_protected_baseline, run_staged_writer_rehearsal, activate_staged_writer_from_rehearsal
        try:
            plan = plan_from_baseline(read_protected_baseline(args.receipt_directory),
                                      expected_container=args.expected_container, target_revision=args.revision)
            kwargs = dict(binary=args.native_binary, binary_manifest=args.native_binary_manifest,
                          binary_sha256=args.native_binary_sha256, backup=args.closed_backup,
                          backup_sha256=args.closed_backup_sha256, stage_directory=args.stage_directory,
                          evidence_directory=args.stage_evidence_directory)
            if args.action == 'native-writer-activate-stage':
                activate_staged_writer_from_rehearsal(
                    plan, **kwargs, rehearsal_evidence_directory=args.rehearsal_evidence_directory, port=args.port)
                raise RuntimeError('staged activation process did not replace operator')
            result = run_staged_writer_rehearsal(plan, **kwargs)
        except RuntimeError as error:
            parser.error(str(error))
        print(json.dumps(result))
        return
    if args.action == 'native-writer-cutover-plan':
        if not (args.dry_run and args.revision and args.expected_container and args.receipt_directory):
            parser.error('native-writer-cutover-plan requires --dry-run, --revision, --expected-container and --receipt-directory')
        # Planning-only. Never invoke Docker, acquire a writer or read DB data.
        if __package__:
            from .native_writer_cutover import plan_from_baseline, read_protected_baseline, dry_run_report
        else:
            from native_writer_cutover import plan_from_baseline, read_protected_baseline, dry_run_report
        try:
            plan = plan_from_baseline(read_protected_baseline(args.receipt_directory),
                                      expected_container=args.expected_container,
                                      target_revision=args.revision)
        except RuntimeError as error:
            parser.error(str(error))
        print(json.dumps(dry_run_report(plan)))
        return
    if args.action == 'install-voice':
        from voice_container import install
        if not args.role or not args.image:
            parser.error('install-voice requires --role and immutable --image')
        print(json.dumps(install(args.image, args.role, args.name, args.config_dir, args.data_dir, args.port)))
        return
    if args.action == 'archive-voice':
        if not args.receipt_directory:
            parser.error('archive-voice requires --receipt-directory')
        print(json.dumps(archive_voice(args.receipt_directory), sort_keys=True))
        return
    if args.action == 'reconcile-backend':
        if not all((args.revision, args.expected_container, args.receipt_directory)):
            parser.error('reconcile-backend requires --revision, --expected-container and --receipt-directory')
        reconcile_backend(revision=args.revision,
                          expected_container=args.expected_container,
                          receipt_directory=args.receipt_directory, dry_run=args.dry_run)
        return
    if args.action == 'rollback-completed-backend':
        if not all((args.expected_container, args.receipt_directory, args.outcome_directory)):
            parser.error('rollback-completed-backend requires --expected-container, --receipt-directory and --outcome-directory')
        print(json.dumps(rollback_completed_backend(receipt_directory=args.receipt_directory,
            outcome_directory=args.outcome_directory, expected_container=args.expected_container, inspect_only=args.inspect_only)))
        return
    if args.action == 'replace-backend':
        if not all((args.image, args.revision, args.expected_container, args.receipt_directory)):
            parser.error('replace-backend requires --image, --revision, --expected-container and --receipt-directory')
        replace_backend(image=args.image, revision=args.revision, expected_container=args.expected_container,
                        receipt_directory=args.receipt_directory)
        return
    if args.action == 'context':
        if not args.output:
            parser.error('context requires --output')
        build_context(args.output, portable_voice=args.portable_voice, revision=args.revision)
    else:
        globals()[args.action]()


if __name__ == '__main__':
    main()
