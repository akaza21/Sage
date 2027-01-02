use sage_core::artifacts::{
    ArtifactKind, ArtifactMediaSource, CreateAnnotationInput, CreateArtifactInput,
    MAX_ARTIFACT_BLOB_BYTES, SpatialAnchor,
};
use sage_core::error::AppError;
use sage_db::artifacts::ArtifactStore;
use sage_test_support::temp_dir::TestTempDir;

const PNG_1X1_ALPHA: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const GIF_2X2: &[u8] = b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x02\x44\x01\x00\x3b";

fn png_with_width(width: u32) -> Vec<u8> {
    let mut bytes = PNG_1X1_ALPHA.to_vec();
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes
}

fn create_image_artifact(store: &ArtifactStore, chat_id: &str, id: &str, manifest_json: &str) {
    store
        .create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: chat_id.into(),
            turn_id: None,
            id: id.into(),
            title: id.into(),
            kind: ArtifactKind::Image,
            language: None,
            content: manifest_json.into(),
            summary: "Image".into(),
            actionable: false,
            now_ms: 10,
        })
        .unwrap();
}

#[test]
fn media_blob_store_deduplicates_chunks_and_enforces_magic_and_dimension_caps() {
    let dir = TestTempDir::new("sage-media-blobs");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();

    let png_manifest = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    assert_eq!(png_manifest.sage_media, 1);
    assert_eq!(png_manifest.source, ArtifactMediaSource::Blob);
    assert_eq!(png_manifest.mime, "image/png");
    assert_eq!(
        (png_manifest.width, png_manifest.height),
        (Some(1), Some(1))
    );
    assert!(png_manifest.has_alpha);
    let sha = png_manifest.sha256.as_deref().unwrap();
    let blob_path = dir
        .join("artifacts")
        .join("blobs")
        .join(format!("{sha}.png"));
    assert!(blob_path.is_file());

    let second = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    assert_eq!(second.sha256, png_manifest.sha256);

    let part1 = store.read_media_blob(sha, "png", 0, 24).unwrap();
    assert!(!part1.eof);
    let part2 = store.read_media_blob(sha, "png", 24, 1024).unwrap();
    assert!(part2.eof);
    let joined = [part1.bytes, part2.bytes].concat();
    assert_eq!(joined, PNG_1X1_ALPHA);

    let gif_manifest = store.store_media_blob(GIF_2X2, Some("gif")).unwrap();
    assert_eq!(
        (gif_manifest.width, gif_manifest.height),
        (Some(2), Some(2))
    );
    assert_eq!(gif_manifest.mime, "image/gif");

    let mut mp3_two_frames = vec![0u8; 834];
    mp3_two_frames[0..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    mp3_two_frames[417..421].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    for (valid_bytes, expected_mime, expected_ext) in [
        (
            b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00".as_slice(),
            "video/mp4",
            "mp4",
        ),
        (
            b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00".as_slice(),
            "video/quicktime",
            "mov",
        ),
        (
            b"ID3\x03\x00\x00\x00\x00\x00\x00".as_slice(),
            "audio/mpeg",
            "mp3",
        ),
        (mp3_two_frames.as_slice(), "audio/mpeg", "mp3"),
    ] {
        let m = store.store_media_blob(valid_bytes, None).unwrap();
        assert_eq!(m.mime, expected_mime);
        assert_eq!(m.ext.as_deref(), Some(expected_ext));
    }

    let huge_dim_png = png_with_width(9000);
    let oversized = vec![0u8; MAX_ARTIFACT_BLOB_BYTES + 1];
    let mut utf16_long = vec![0xFF, 0xFE];
    for _ in 0..200 {
        utf16_long.extend_from_slice(b"a\x00");
    }
    for bad in [
        b"".as_slice(),
        b"not-an-image",
        b"\xFF\xFEh\x00i\x00",
        &utf16_long,
        b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00",
        b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x00",
        b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00",
        b"\x00\x00\x00\x18ftypXXXX\x00\x00\x00\x00",
        &huge_dim_png,
        &oversized,
    ] {
        assert!(store.store_media_blob(bad, None).is_err());
    }
    for (bad_sha, bad_ext) in [
        ("../escape", "png"),
        (
            "UPPERCASE0000000000000000000000000000000000000000000000000000000",
            "png",
        ),
        (sha, "exe"),
    ] {
        assert!(matches!(
            store.read_media_blob(bad_sha, bad_ext, 0, 64),
            Err(AppError::InvalidRequest(_))
        ));
    }
}

#[test]
fn purging_chats_deletes_unreferenced_blobs_and_in_memory_store_enforces_cap() {
    let dir = TestTempDir::new("sage-media-blob-gc");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let manifest = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    let manifest_json = manifest.to_json_string().unwrap();
    let sha = manifest.sha256.as_deref().unwrap();
    let blob_path = dir
        .join("artifacts")
        .join("blobs")
        .join(format!("{sha}.png"));

    create_image_artifact(&store, "chat-1", "logo", &manifest_json);
    create_image_artifact(&store, "chat-2", "logo", &manifest_json);
    assert!(blob_path.is_file());

    store.purge_chat("p1", "chat-1").unwrap();
    assert!(blob_path.is_file());
    assert!(store.read_media_blob(sha, "png", 0, 128).is_ok());

    store.purge_chat("p1", "chat-2").unwrap();
    assert!(!blob_path.exists());

    let mem = ArtifactStore::open_in_memory().unwrap();
    for width in 1..=64u32 {
        let m = mem
            .store_media_blob(&png_with_width(width), Some("png"))
            .unwrap();
        create_image_artifact(
            &mem,
            "mem-chat",
            &format!("img-{width}"),
            &m.to_json_string().unwrap(),
        );
    }
    let overflow = mem.store_media_blob(&png_with_width(65), Some("png"));
    assert!(matches!(overflow, Err(AppError::ResourceLimit(_))));

    mem.purge_chat("p1", "mem-chat").unwrap();
    assert!(
        mem.store_media_blob(&png_with_width(65), Some("png"))
            .is_ok()
    );
}

#[test]
fn spatial_pin_and_rect_annotations_persist_and_reject_invalid_coordinates() {
    let dir = TestTempDir::new("sage-spatial-annotations");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let manifest = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    create_image_artifact(&store, "c1", "logo", &manifest.to_json_string().unwrap());

    for (id, anchor) in [
        ("ann-pin", SpatialAnchor::pin(0.42, 0.65)),
        ("ann-rect", SpatialAnchor::rect(0.10, 0.20, 0.30, 0.25)),
    ] {
        store
            .create_annotation(&CreateAnnotationInput {
                id: id.into(),
                project_id: "p1".into(),
                chat_id: "c1".into(),
                artifact_id: "logo".into(),
                version: Some(1),
                quote: format!("Image {} {}", anchor.kind_str(), anchor.format_label()),
                anchor: anchor.format_label(),
                anchor_kind: Some(anchor.kind_str().into()),
                anchor_json: Some(anchor.to_json_string().unwrap()),
                comment: format!("Adjust {id}"),
                now_ms: 20,
            })
            .unwrap();
    }

    store
        .create_annotation(&CreateAnnotationInput {
            id: "ann-widget".into(),
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: "logo".into(),
            version: Some(1),
            quote: "Pass: 99%".into(),
            anchor: sage_core::artifacts::format_widget_anchor("Metric", "0.1", Some("Pass")),
            anchor_kind: Some("widget".into()),
            anchor_json: Some(sage_core::artifacts::format_widget_anchor_json(
                "Metric",
                "0.1",
                Some("Pass"),
            )),
            comment: "Check pass threshold".into(),
            now_ms: 21,
        })
        .unwrap();

    let loaded = store.read_artifact("p1", "c1", "logo", None).unwrap();
    assert_eq!(loaded.annotations.len(), 3);
    assert_eq!(loaded.annotations[0].anchor_kind, "pin");
    assert_eq!(
        SpatialAnchor::parse(
            &loaded.annotations[0].anchor_kind,
            loaded.annotations[0].anchor_json.as_deref()
        ),
        Some(SpatialAnchor::pin(0.42, 0.65))
    );
    assert_eq!(loaded.annotations[1].anchor_kind, "rect");
    assert_eq!(
        SpatialAnchor::parse(
            &loaded.annotations[1].anchor_kind,
            loaded.annotations[1].anchor_json.as_deref()
        ),
        Some(SpatialAnchor::rect(0.10, 0.20, 0.30, 0.25))
    );
    assert_eq!(loaded.annotations[2].anchor_kind, "widget");
    assert_eq!(
        loaded.annotations[2].anchor_json.as_deref(),
        Some(r#"{"kind":"Metric","path":"0.1","label":"Pass"}"#)
    );

    for (bad_kind, bad_json) in [
        ("pin", Some(r#"{"x":1.5,"y":0.5}"#)),
        ("rect", Some(r#"{"x":0.5,"y":0.5}"#)),
        ("widget", Some("{not valid json")),
        ("bogus", None),
    ] {
        let err = store.create_annotation(&CreateAnnotationInput {
            id: "bad-ann".into(),
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: "logo".into(),
            version: Some(1),
            quote: "q".into(),
            anchor: "a".into(),
            anchor_kind: Some(bad_kind.into()),
            anchor_json: bad_json.map(str::to_owned),
            comment: "c".into(),
            now_ms: 30,
        });
        assert!(err.is_err(), "{bad_kind:?} {bad_json:?}");
    }
}
