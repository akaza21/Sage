use std::fs;

use sage_gpui::runtime::BackendRuntime;
use uuid::Uuid;

#[test]
fn antigravity_version_models_and_quota_probes_start_only_when_needed() {
    let profile = std::env::temp_dir().join(format!("sage-gpui-antigravity-{}", Uuid::new_v4()));
    let bin_dir = profile.join("bin");
    fs::create_dir_all(&bin_dir).expect("create temp dir");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let agy_usage_marker = bin_dir.join("agy-usage.marker");
    let agy_ver_marker = bin_dir.join("agy-version.marker");
    let agy_models_marker = bin_dir.join("agy-models.marker");
    let agy_fail_models_flag = bin_dir.join("agy-fail-models.flag");
    let agy_exe = bin_dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    let write_agy_shim = |version: &str| {
        #[cfg(windows)]
        {
            let src_rs = bin_dir.join("agy_fixture.rs");
            let code = format!(
                "use std::io::Write;\n\
                 fn main() {{\n\
                   let args: Vec<String> = std::env::args().collect();\n\
                   let exe = std::env::current_exe().unwrap();\n\
                   match args.get(1).map(String::as_str) {{\n\
                     Some(\"--version\") => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-version.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"ver\");\n\
                       if \"{version}\" == \"FAIL\" {{ std::process::exit(1); }}\n\
                       println!(\"agy {version}\");\n\
                     }}\n\
                     Some(\"models\") => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-models.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"models\");\n\
                       if exe.with_file_name(\"agy-fail-models.flag\").exists() {{ std::process::exit(1); }}\n\
                       println!(\"gemini-4-neon\\tGemini 4 Neon\");\n\
                     }}\n\
                     _ => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-usage.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"hit\");\n\
                       println!(\"{{{{}}}}\");\n\
                     }}\n\
                   }}\n\
                 }}\n"
            );
            fs::write(&src_rs, code).expect("write agy fixture rs");
            let mut cmd = std::process::Command::new("rustc");
            cmd.arg(&src_rs).arg("-o").arg(&agy_exe);
            if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
                cmd.arg("-C").arg(format!("linker={linker}"));
            }
            let out = cmd.output().expect("compile agy.exe fixture");
            assert!(
                out.status.success(),
                "rustc agy.exe fixture failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let _ = fs::remove_file(&src_rs);
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(
                &agy_exe,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo ver >> \"{}\"\n  [ \"{version}\" = \"FAIL\" ] && exit 1\n  echo \"agy {version}\"\n  exit 0\nfi\nif [ \"$1\" = \"models\" ]; then\n  echo models >> \"{}\"\n  [ -f \"{}\" ] && exit 1\n  printf 'gemini-4-neon\\tGemini 4 Neon\\n'\n  exit 0\nfi\necho hit >> \"{}\"\necho '{{}}'\n",
                    agy_ver_marker.display(),
                    agy_models_marker.display(),
                    agy_fail_models_flag.display(),
                    agy_usage_marker.display(),
                ),
            )
            .expect("write agy probe sh");
            let mut perms = fs::metadata(&agy_exe).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&agy_exe, perms).unwrap();
        }
    };
    write_agy_shim("1.5.22");
    let ver_cache_path = profile.join("v5-harness-versions.json");
    let present = vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe.clone(),
            version: None,
        },
        sage_acp_core::DiscoverySource::Override,
    )];
    let cold_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path.clone());
    let first = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &cold_cache,
        |_| {},
    );
    assert_eq!(first[0].0.version.as_deref(), Some("1.5.22"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "V5: cold discovery probes --version once"
    );
    let warm_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path.clone());
    let second = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &warm_cache,
        |_| {},
    );
    assert_eq!(second[0].0.version.as_deref(), Some("1.5.22"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "V5: warm restart must reuse persisted version with ZERO agy --version launch"
    );
    write_agy_shim("1.5.230");
    let after_upgrade_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path);
    let upgraded = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &after_upgrade_cache,
        |_| {},
    );
    assert_eq!(upgraded[0].0.version.as_deref(), Some("1.5.230"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2,
        "V5: changing binary length/mtime must re-probe --version once"
    );

    write_agy_shim("FAIL");
    let fail_cache_path = profile.join("t5-fail-versions.json");
    let fail_cold = sage_acp_core::DisplayVersionCache::open_persisted(fail_cache_path.clone());
    let fail_r1 = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &fail_cold,
        |_| {},
    );
    assert_eq!(fail_r1[0].0.version, None);
    let fail_hits = fs::read_to_string(&agy_ver_marker)
        .unwrap_or_default()
        .lines()
        .count();
    let fail_warm = sage_acp_core::DisplayVersionCache::open_persisted(fail_cache_path);
    let fail_r2 = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &fail_warm,
        |_| {},
    );
    assert_eq!(fail_r2[0].0.version, None);
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        fail_hits,
        "T5: failed --version must stay negatively cached across restart with 0 extra launches"
    );

    write_agy_shim("1.5.230");
    let models_cache_path = profile.join("t5-agy-models.json");
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path.clone());
    rt.engine().harnesses().apply_discovery_with_sources(vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe.clone(),
            version: Some("1.5.230".to_owned()),
        },
        sage_acp_core::DiscoverySource::Override,
    )]);
    assert!(
        rt.engine()
            .harnesses()
            .binding_registry()
            .for_harness("antigravity")
            .is_some_and(|r| r.admission_available()),
        "W4/V5: admitted agy shim must be available before driving quota/models probe"
    );
    let (m1, m2) = std::thread::scope(|s| {
        let h1 = s.spawn(|| rt.models_for_harness("antigravity"));
        let h2 = s.spawn(|| rt.models_for_harness("antigravity"));
        (h1.join().unwrap(), h2.join().unwrap())
    });
    assert!(m1.iter().any(|m| m.id == "gemini-4-neon") && m2.len() == m1.len());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "T5: concurrent agy models calls must coalesce to 1 subprocess"
    );
    sage_acp_service::configure_antigravity_models_cache_path(profile.join("other-empty.json"));
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path.clone());
    assert!(
        rt.models_for_harness("antigravity")
            .iter()
            .any(|m| m.id == "gemini-4-neon")
    );
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "T5: warm restart must serve persisted agy models with 0 launches"
    );
    fs::write(&agy_fail_models_flag, "1").unwrap();
    write_agy_shim("1.5.2400");
    rt.engine().harnesses().apply_discovery_with_sources(vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe,
            version: Some("1.5.2400".to_owned()),
        },
        sage_acp_core::DiscoverySource::Override,
    )]);
    assert!(rt.models_for_harness("antigravity").is_empty());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2
    );
    sage_acp_service::configure_antigravity_models_cache_path(profile.join("other-empty2.json"));
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path);
    assert!(rt.models_for_harness("antigravity").is_empty());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2,
        "T5: failed agy models must persist backoff across restart with 0 extra launches"
    );

    let mut rx = rt.subscribe();
    let wait_quota_events =
        |rx: &mut tokio::sync::broadcast::Receiver<sage_gpui::runtime::BackendEvent>,
         want: usize| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut seen = 0usize;
            while seen < want && std::time::Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(sage_gpui::runtime::BackendEvent::QuotaUpdated(_)) => seen += 1,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(15)),
                }
            }
            assert_eq!(seen, want, "expected {want} QuotaUpdated events");
        };
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::Background);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "claude".into(),
    });
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "codex".into(),
    });
    wait_quota_events(&mut rx, 3);
    sage_acp_core::visibility::set_window_minimized(true);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "antigravity".into(),
    });
    assert!(
        !agy_usage_marker.exists(),
        "V1/W4: Background + OnDemand(claude+codex) and unfocused probes must never launch Antigravity"
    );
    sage_acp_core::visibility::set_window_minimized(false);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::Background);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "antigravity".into(),
    });
    wait_quota_events(&mut rx, 2);
    assert!(
        agy_usage_marker.exists(),
        "T4/W4 positive control: focused OnDemand(antigravity) queued during Background must run"
    );

    let _ = fs::remove_dir_all(&profile);
}
