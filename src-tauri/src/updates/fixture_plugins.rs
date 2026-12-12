//! Offline Update Lab acceptance. Only the signed resources and the fixture App
//! identity come from the bundle. No OS plugin runtime or user inventory is opened.
use super::{
    cache, commit_guard, AppHandle, Cache, PublicPluginService, Result, UpdateService, MAX_PLUGIN,
};
use crate::public_plugins::management_macos::{
    CommandPreference, Error, ManagementState, Preview, Snapshot, SourceKind,
};
use std::{fs, path::Path, sync::Arc};

const NOTES: &str = "com.uipilot.notes";
const HISTORY: &str = "com.uipilot.clipboard-history";
const TIMER: &str = "com.uipilot.pomodoro";
const FAILED: &str = "隔离插件更新验收失败";

fn commit(
    state: &ManagementState,
    root: &Path,
    updates: &UpdateService,
    preview: &Preview,
    revision: &str,
) -> Result<Snapshot> {
    // Never grant extra permissions, even if the fixture package changes.
    if !preview.required_permissions.is_empty() || !preview.plugin.permissions.is_empty() {
        return Err("隔离示例插件不应包含权限");
    }
    let _lease = commit_guard().map_err(|_| FAILED)?;
    let epoch = state.epoch().map_err(Error::code)?;
    let next = state
        .commit_install(root, epoch, &preview.token, revision, vec![])
        .map_err(Error::code)?;
    updates.refresh_installed();
    if next.revision == revision {
        return Err(FAILED);
    }
    Ok(next)
}

pub(super) async fn verify(app: &AppHandle) -> Result<()> {
    let scratch = tempfile::tempdir().map_err(|_| FAILED)?;
    let root = scratch.path().canonicalize().map_err(|_| FAILED)?;
    let fresh = |state: &Arc<ManagementState>| {
        let plugins = Arc::new(PublicPluginService::new(state.clone(), root.clone()));
        UpdateService::create(app, &plugins, Cache(root.join("cache")))
    };
    // A manual check before import must not auto-bind the same-content timer.
    cache::write(&root.join("cache/automatic"), b"0")?;
    let state = Arc::new(ManagementState::default());
    let updates = fresh(&state);
    updates.run(None).await?;
    let mut paths = Vec::new();
    for id in [NOTES, HISTORY, TIMER] {
        let name = format!("manual-{id}-1.0.0.uipilot-plugin");
        let bytes = crate::updates::fixture::resource(&name, MAX_PLUGIN)?;
        let path = root.join(name);
        fs::write(&path, bytes).map_err(|_| FAILED)?;
        paths.push(path);
    }
    let (batch, mut revision) = state
        .with(&root, |m| {
            let revision = m.list()?.revision;
            let selection = m.reserve(SourceKind::Archive, &revision)?;
            Ok((m.selected_archives(selection, &paths)?, revision))
        })
        .map_err(Error::code)?;
    if batch.previews.len() != 3 {
        return Err("隔离插件批量导入失败");
    }
    for preview in &batch.previews {
        revision = commit(&state, &root, &updates, preview, &revision)?.revision;
    }
    let mut current = state
        .with(&root, |m| {
            let settings = [("count".into(), serde_json::json!(5))].into();
            let saved = m.settings(NOTES, &settings, &revision)?;
            let named = m.command_preference(
                NOTES,
                "default",
                CommandPreference {
                    name_override: Some("lab-notes".into()),
                    favorite: true,
                    ..Default::default()
                },
                &saved.revision,
            )?;
            m.enabled(HISTORY, false, &named.revision)
        })
        .map_err(Error::code)?;

    updates.run(None).await?;
    let offers = updates.snapshot().ok_or(FAILED)?.plugins;
    if offers.len() != 3
        || offers.iter().any(|p| {
            p.status != "available"
                || !p.switch_source
                || p.current_version != "1.0.0"
                || p.version
                    != if p.plugin_id == TIMER {
                        "1.0.0"
                    } else {
                        "1.1.0"
                    }
        })
    {
        return Err("未发现预期的三个切源候选");
    }
    for offer in &offers {
        updates.run(Some(&offer.candidate_id)).await?;
    }
    drop(updates);
    // Resume using only the downloaded bytes, as on a subsequent offline start.
    let updates = fresh(&state);
    updates.recover();
    let mut previews = Vec::new();
    for offer in &offers {
        let archive = updates.official_archive(&offer.plugin_id, &offer.candidate_id, true)?;
        let preview = state
            .with(&root, |m| m.prepare_official(archive, &current.revision))
            .map_err(Error::code)?;
        if preview.expected_revision != current.revision
            || preview.plugin.plugin_id != offer.plugin_id
            || preview.plugin.version != offer.version
        {
            return Err(FAILED);
        }
        previews.push(preview);
    }
    for (index, preview) in previews.iter().enumerate() {
        let next = commit(&state, &root, &updates, preview, &current.revision)?;
        if (next.authority_revision == current.authority_revision)
            != (preview.plugin.plugin_id == TIMER)
            || updates.snapshot().ok_or(FAILED)?.plugins.len() != 2 - index
        {
            return Err("切源应保留原插件，已完成的项目不应重复提示");
        }
        current = next;
    }
    drop(updates);
    drop(state);
    let state = Arc::new(ManagementState::default());
    let updates = fresh(&state);
    let saved = state.with(&root, |m| m.list()).map_err(Error::code)?;
    let row = |id: &str| {
        saved
            .plugins
            .iter()
            .find(|p| p.plugin_id == id)
            .ok_or(FAILED)
    };
    let notes = row(NOTES)?;
    if notes.version != "1.1.0"
        || notes.values.get("count").and_then(|v| v.as_u64()) != Some(5)
        || !notes
            .commands
            .iter()
            .any(|c| c.name == "lab-notes" && c.favorite)
        || row(HISTORY)?.enabled
        || row(HISTORY)?.version != "1.1.0"
        || row(TIMER)?.version != "1.0.0"
    {
        return Err("插件更新后未保留设置、收藏或启用状态");
    }
    updates.recover();
    updates.run(None).await?;
    let after = updates.snapshot().ok_or(FAILED)?;
    if after.plugin_error.is_some() || !after.plugins.is_empty() || !after.newer.is_empty() {
        return Err("二次检查异常或重复提示插件更新");
    }
    println!(
        "Isolated plugin import, offline recovery, source switch, upgrades and recheck passed"
    );
    Ok(())
}
