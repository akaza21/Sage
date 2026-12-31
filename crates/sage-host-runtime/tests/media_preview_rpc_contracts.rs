use std::fs;
use std::sync::Arc;

use sage_core::artifacts::MAX_ARTIFACT_BLOB_CHUNK_BYTES;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse, WorkspaceOpRequest,
    WorkspaceOpResponse,
};
use sage_host_runtime::{HostRunMode, LocalHostEngine};
use sage_test_support::temp_dir::TestTempDir;

const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

#[test]
fn host_rpcs_serve_confined_media_blobs_and_workspace_previews_and_reject_escapes() {
    let profile = TestTempDir::new("sage-host-media-profile");
    let workspace = TestTempDir::new("sage-host-media-ws");
    fs::write(workspace.join("logo.png"), PNG_1X1).unwrap();
    fs::write(workspace.join("notes.md"), "# Hello\nPreview body").unwrap();
    fs::write(
        workspace.join("bad.svg"),
        r#"<svg><script>alert(1)</script></svg>"#,
    )
    .unwrap();

    let engine = Arc::new(
        LocalHostEngine::open_in(profile.path().to_path_buf(), HostRunMode::InProcess).unwrap(),
    );
    let project = engine
        .create_project(workspace.path())
        .unwrap()
        .project
        .expect("project");
    let root_id = project.roots[0].id.clone();
    let call = |req: HostRequest| {
        let eng = Arc::clone(&engine);
        engine
            .tokio_handle()
            .block_on(async move { eng.dispatch("test-client", req).await })
    };

    let manifest = engine
        .database()
        .artifacts()
        .store_media_blob(PNG_1X1, Some("png"))
        .unwrap();
    let sha = manifest.sha256.unwrap();
    let blob_resp = call(HostRequest::ArtifactOp(ArtifactOpRequest::ReadBlob {
        sha256: sha,
        ext: "png".into(),
        offset: 0,
        max_bytes: MAX_ARTIFACT_BLOB_CHUNK_BYTES as u32,
    }))
    .unwrap();
    let HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
        bytes,
        total_bytes,
        mime,
        eof,
        ..
    }) = blob_resp
    else {
        panic!("expected BlobChunk");
    };
    assert_eq!(bytes, PNG_1X1);
    assert_eq!(total_bytes, PNG_1X1.len() as u64);
    assert_eq!(mime, "image/png");
    assert!(eof);

    for (rel, expected_mime, expected_text, expected_bytes) in [
        ("logo.png", "image/png", false, PNG_1X1),
        (
            "notes.md",
            "text/markdown",
            true,
            b"# Hello\nPreview body".as_slice(),
        ),
    ] {
        let resp = call(HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
            project_id: project.id.clone(),
            resource: ResourceRef {
                root_id: root_id.clone(),
                relative_path: rel.into(),
            },
            offset: 0,
            max_bytes: MAX_ARTIFACT_BLOB_CHUNK_BYTES as u32,
        }))
        .unwrap();
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::PreviewChunk {
            bytes,
            mime,
            is_text,
            eof,
            ..
        }) = resp
        else {
            panic!("expected PreviewChunk for {rel}");
        };
        assert_eq!(
            (mime.as_str(), is_text, eof),
            (expected_mime, expected_text, true)
        );
        assert_eq!(bytes, expected_bytes);
    }

    for bad_rel in [
        "file:///etc/passwd",
        r"\\server\share\secret.png",
        "../outside.png",
        "bad.svg",
    ] {
        let res = call(HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
            project_id: project.id.clone(),
            resource: ResourceRef {
                root_id: root_id.clone(),
                relative_path: bad_rel.into(),
            },
            offset: 0,
            max_bytes: 1024,
        }));
        assert!(res.is_err(), "must reject {bad_rel}");
    }
}
