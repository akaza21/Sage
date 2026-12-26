use sage_core::error::{AppError, AppResult};
use uuid::Uuid;

use super::{
    backup::{VerifiedBackup, load_retained_pair},
    fingerprint::{database_fingerprint, file_fingerprint, open_read_only},
    invalid,
    manifest::{
        AppIdentity, ManifestVersion, ReplacementBuildIntent, ReplacementManifest, read,
        write_stage,
    },
    paths::{MigrationPaths, file_name},
    stage_owner,
};
use sage_core::files::remove_synced;

pub(super) fn begin(paths: &MigrationPaths, backup: &VerifiedBackup) -> AppResult<()> {
    if paths.has_replacement_artifact() {
        return invalid("replacement build cannot begin over existing migration artifacts");
    }
    let intent = ReplacementBuildIntent {
        schema_version: ManifestVersion,
        app_identity: AppIdentity::Sage,
        source_database: backup.source.database.clone(),
        backup: backup.backup_file.clone(),
        backup_database: backup.source.database.clone(),
        replacement_stage_name: file_name(&paths.replacement_stage)?.into(),
        replacement_manifest_name: file_name(&paths.replacement_manifest)?.into(),
        nonce: Uuid::new_v4(),
    };
    write_stage(&paths.replacement_build_intent, &intent)
}

pub(super) fn resume(paths: &MigrationPaths) -> AppResult<()> {
    let intent = read_intent(paths)?;
    if paths.replacement_manifest.exists() {
        return finalize_published_manifest(paths);
    }
    if paths.has_retired() {
        return invalid("replacement build intent coexists with retired source artifacts");
    }
    let source = super::probe::inspect_live(paths)?
        .ok_or_else(|| AppError::InvalidRequest("replacement build source is absent".into()))?;
    if !source.schema.is_legacy() || source != intent.source_database {
        return invalid("replacement build source no longer matches its intent");
    }
    let backup = load_retained_pair(paths)?;
    validate_backup(&intent, &backup)?;

    stage_owner::remove_owned_partial(paths.replacement_build(), intent.nonce)?;
    super::build_replacement(paths, &backup, intent.nonce)?;
    let source_after_checkpoint = super::checkpoint_source(paths, &backup)?;
    let replacement = file_fingerprint(&paths.replacement_stage)?;
    let replacement_connection = open_read_only(&paths.replacement_stage)?;
    let replacement_database = database_fingerprint(&replacement_connection)?;
    super::verify_current(&replacement_connection)?;
    drop(replacement_connection);
    let manifest = ReplacementManifest {
        schema_version: ManifestVersion,
        app_identity: AppIdentity::Sage,
        source_before_checkpoint: backup.source,
        source_after_checkpoint,
        backup: backup.backup_file,
        replacement,
        replacement_database,
    };
    write_stage(&paths.replacement_manifest, &manifest)?;
    finalize_published_manifest(paths)
}

pub(super) fn finalize_published_manifest(paths: &MigrationPaths) -> AppResult<()> {
    let intent = read_intent(paths)?;
    let manifest: ReplacementManifest = read(&paths.replacement_manifest)?;
    let backup = load_retained_pair(paths)?;
    validate_backup(&intent, &backup)?;
    if manifest.source_after_checkpoint.database != intent.source_database
        || manifest.source_before_checkpoint != backup.source
        || manifest.backup != intent.backup
    {
        return invalid("replacement manifest does not match its build intent");
    }
    let build = paths.replacement_build();
    let bound = stage_owner::verify_bound_stage(build, intent.nonce, false)?;
    if file_fingerprint(&paths.replacement_stage)? != manifest.replacement {
        return invalid("replacement stage bytes do not match both manifests");
    }
    let replacement = open_read_only(&paths.replacement_stage)?;
    super::verify_current(&replacement)?;
    if database_fingerprint(&replacement)? != manifest.replacement_database {
        return invalid("replacement stage logical fingerprint does not match its manifest");
    }
    drop(replacement);
    bound.retire_journal(build)?;
    remove_synced(&paths.replacement_stage_owner)?;
    remove_synced(&paths.replacement_build_intent)
}

pub(super) fn read_intent(paths: &MigrationPaths) -> AppResult<ReplacementBuildIntent> {
    let intent: ReplacementBuildIntent = read(&paths.replacement_build_intent)?;
    if intent.replacement_stage_name != file_name(&paths.replacement_stage)?
        || intent.replacement_manifest_name != file_name(&paths.replacement_manifest)?
        || !intent.source_database.schema.is_legacy()
    {
        return invalid("replacement build intent names or schema are invalid");
    }
    Ok(intent)
}

fn validate_backup(intent: &ReplacementBuildIntent, backup: &VerifiedBackup) -> AppResult<()> {
    if backup.source.database != intent.source_database
        || backup.backup_file != intent.backup
        || intent.backup_database != intent.source_database
    {
        return invalid("verified backup no longer matches replacement build intent");
    }
    Ok(())
}
