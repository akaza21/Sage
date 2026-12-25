pub fn discovered(version: &str) -> (sage_acp_core::PiLaunchDiscovery, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("sage-pi-admission-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("cli.js");
    let node = root.join("node.exe");
    std::fs::write(&entry, b"console.log('pi')\n").unwrap();
    std::fs::write(&node, b"synthetic node").unwrap();
    let digest = |path: &std::path::PathBuf| sage_acp_core::sha256_file(path).unwrap();
    (
        sage_acp_core::PiLaunchDiscovery::Present(Box::new(sage_acp_core::DiscoveredPiLaunch {
            entrypoint_sha256: digest(&entry),
            node_sha256: digest(&node),
            entrypoint_path: entry,
            package_version: version.into(),
            node_engine: ">=20.6.0".into(),
            node_path: node,
            node_version: "22.18.0".into(),
        })),
        root,
    )
}
