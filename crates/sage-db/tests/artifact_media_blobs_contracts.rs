use sage_core::artifacts::{
    ArtifactKind, ArtifactMediaSource, CreateAnnotationInput, CreateArtifactInput,
    MAX_ARTIFACT_BLOB_BYTES, SpatialAnchor,
};
use sage_core::error::AppError;
use sage_db::artifacts::ArtifactStore;
use sage_test_support::temp_dir::TestTempDir;

// 1x1 RGBA PNG with transparent pixel (color_type = 6).
const PNG_1X1_ALPHA: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

// Minimal valid GIF89a 2x2 header.
const GIF_2X2: &[u8] = b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x02\x44\x01\x00\x3b";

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

    // Storing identical bytes deduplicates to the exact same sha256 and file.
    let second = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    assert_eq!(second.sha256, png_manifest.sha256);

    // Chunked read round-trips exact bytes.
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

    // Table-driven rejections: corrupt magic, >8192px header, >16 MiB, invalid read keys.
    let mut huge_dim_png = PNG_1X1_ALPHA.to_vec();
    huge_dim_png[16..20].copy_from_slice(&9000u32.to_be_bytes());
    let oversized = vec![0u8; MAX_ARTIFACT_BLOB_BYTES + 1];
    for bad in [b"".as_slice(), b"not-an-image", &huge_dim_png, &oversized] {
        assert!(store.store_media_blob(bad, Some("png")).is_err());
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
fn spatial_pin_and_rect_annotations_persist_and_reject_invalid_coordinates() {
    let dir = TestTempDir::new("sage-spatial-annotations");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let manifest = store.store_media_blob(PNG_1X1_ALPHA, Some("png")).unwrap();
    store
        .create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "logo".into(),
            title: "Logo".into(),
            kind: ArtifactKind::Image,
            language: None,
            content: manifest.to_json_string().unwrap(),
            summary: "App mark".into(),
            actionable: false,
            now_ms: 10,
        })
        .unwrap();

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

    let loaded = store.read_artifact("p1", "c1", "logo", None).unwrap();
    assert_eq!(loaded.annotations.len(), 2);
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

    for (bad_kind, bad_json) in [
        ("pin", Some(r#"{"x":1.5,"y":0.5}"#)),
        ("rect", Some(r#"{"x":0.5,"y":0.5}"#)),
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
