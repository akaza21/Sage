use super::*;

#[test]
fn every_kind_of_diagram_renders_with_its_text_escaped() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "flowchart TD\nA[Start] --> B{Check}\nB -->|Yes| C((Done))",
            "Flowchart",
            "Start",
        ),
        (
            "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nU->>S: Login\nS-->>U: 200 OK",
            "Sequence",
            "Login",
        ),
        (
            "classDiagram\nAnimal <|-- Duck\nAnimal : +int age\nDuck : +swim()",
            "Class",
            "Duck",
        ),
        (
            "stateDiagram-v2\n[*] --> Idle\nIdle --> Running : start\nRunning --> [*]",
            "State",
            "Running",
        ),
        (
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\n  string id\n}",
            "ER",
            "CUSTOMER",
        ),
        (
            "gantt\ntitle Release\ndateFormat YYYY-MM-DD\nsection Core\nBuild :a1, 2025-01-01, 5d",
            "Gantt",
            "Build",
        ),
        (
            "pie showData\ntitle Runtime\n\"Rust\" : 80\n\"SQL\" : 20",
            "Pie",
            "Rust",
        ),
        (
            "mindmap\n  root((Sage))\n    Agent\n    Editor",
            "Mindmap",
            "Editor",
        ),
        (
            "gitGraph\n  commit id:\"C0\"\n  branch feat\n  checkout feat\n  commit id:\"F1\"\n  checkout main\n  merge feat",
            "GitGraph",
            "C0",
        ),
        (
            "flowchart TD\nA[\"<script>x</script>\"] --> B[1 & 2]",
            "Flowchart",
            "&lt;script&gt;",
        ),
    ];
    for &(src, kind, needle) in cases {
        assert!(is_supported_mermaid_header(src));
        for dark in [true, false] {
            let d = render_mermaid_svg(src, dark).expect("diagram should render");
            assert_eq!(d.kind, kind);
            assert!(d.width > 0.0 && d.height > 0.0 && d.width <= svg_safe::MAX_SVG_DIMENSION);
            let svg = String::from_utf8(d.svg).expect("utf-8");
            assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
            assert!(svg.contains(needle) && !svg.contains("<script>"));
        }
    }
}

#[test]
fn validates_raw_svg_and_blocks_unsafe_payloads() {
    let ok = render_svg_diagram(
        "<svg viewBox=\"0 0 320 180\"><rect width=\"320\" height=\"180\"/></svg>",
    )
    .unwrap();
    assert_eq!((ok.kind, ok.width, ok.height), ("SVG", 320.0, 180.0));
    assert!(
        String::from_utf8(ok.svg)
            .unwrap()
            .contains("xmlns=\"http://www.w3.org/2000/svg\"")
    );
    let preserved = render_svg_diagram("<svg width=\"8000\" height=\"4000\"></svg>").unwrap();
    assert_eq!((preserved.width, preserved.height), (8000.0, 4000.0));
    let clamped = render_svg_diagram("<svg width=\"32768\" height=\"16384\"></svg>").unwrap();
    assert_eq!((clamped.width, clamped.height), (16384.0, 8192.0));

    for bad in [
        "not svg",
        "<svg><script>alert(1)</script></svg>",
        "<svg><image xlink:href=\"file:///etc/passwd\"/></svg>",
        "<svg><use href=\"\\\\evil\\share\\p\"/></svg>",
        "<svg><a href=\"https://evil.example\"><rect/></a></svg>",
        "<svg><foreignObject><div>x</div></foreignObject></svg>",
        "<svg xmlns:s=\"http://www.w3.org/2000/svg\"><s:use xlink:href=\"#a\"/></svg>",
        "<svg xmlns:x=\"http://www.w3.org/2000/svg\"><x:image href=\"file:///etc/passwd\"/></svg>",
        "<svg xmlns:x=\"http://www.w3.org/2000/svg\"><x:image href=\"#local\"/></svg>",
        "<svg><defs><mask id=\"m1\"><rect width=\"10\" height=\"10\" mask=\"url(#m2)\"/></mask><mask id=\"m2\"><rect width=\"10\" height=\"10\"/></mask></defs><rect width=\"10\" height=\"10\" mask=\"url(#m1)\"/></svg>",
        "<svg><style>g { opacity: 0.9; }</style><g><rect width=\"10\" height=\"10\"/></g></svg>",
        "<svg><style><![CDATA[/*</style*/ g{opacity:.9}]]></style><g/></svg>",
        "<svg><g id=\" style='x'\" style=\"&#111;pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
        "<svg><g opacity=\".9\"><style><style></style></style><rect width=\"10\" height=\"10\"/></g></svg>",
        "<svg xmlns:s=\"http://www.w3.org/2000/svg\"><s:style></s:style><use href=\"#a0\"/><style></style></svg>",
        "<svg><g style=\"&#111;pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
        "<svg><g style=\"\\6f pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
        "<svg width=\"100\" height=\"100\"><svg width=\"9\" height=\"9\"><rect width=\"1000\" height=\"1000\"/></svg></svg>",
        "<svg><defs><marker id=\"m1\"><path d=\"M0 0 L1 1\" marker-mid=\"url(#m2)\"/></marker></defs></svg>",
        "<svg><g opacity=\".9\"><rect width=\"10\" height=\"10\" opacity=\".9\"/></g></svg>",
        "<svg><g opacity=\".9\"><g opacity=\".9\"><rect width=\"10\" height=\"10\"/></g></g></svg>",
    ] {
        assert!(render_svg_diagram(bad).is_err(), "must reject {bad}");
    }
    let nested_opacity = format!(
        "<svg>{}<rect width=\"10000\" height=\"10000\"/>{}</svg>",
        "<g opacity=\".9\">".repeat(200),
        "</g>".repeat(200)
    );
    assert!(render_svg_diagram(&nested_opacity).is_err());
    assert!(matches!(
        render_mermaid("flowchart LR\nA-->B\nclick A \"file:///etc/passwd\"", true),
        Err(MermaidError::UnsafeSvg(_))
    ));
}

#[test]
fn enforces_bounds_and_splits_mermaid_and_svg_fences() {
    let big = format!("flowchart TD\n{}", "A --> B\n".repeat(5000));
    assert!(matches!(
        render_mermaid(&big, true),
        Err(MermaidError::InputTooLarge)
    ));
    assert!(matches!(
        render_mermaid("  \n%% only\n", true),
        Err(MermaidError::Empty)
    ));
    assert!(matches!(
        render_mermaid("unknownChart\nfoo: bar", false),
        Err(MermaidError::Unsupported(_))
    ));
    for malformed in [
        "architecture-beta\nservice a] b[",
        "architecture-beta\nservice )(",
        "block-beta\ncolumns 100000000000\na",
        "block-beta\ncolumns 4000000000\na",
        "block-beta\ncolumnsx 100000000000\na",
        "block-beta\ncolumns: 100000000000\na",
        "block-beta\ncolumns\"%%\" 100000000000\na",
    ] {
        assert!(
            render_mermaid(malformed, true).is_err(),
            "malformed mermaid must return Err without panicking: {malformed}"
        );
    }
    assert!(!is_supported_mermaid_header("pipeline\nstep: 1"));

    let md = "Intro\n```mermaid\nflowchart TD\nA --> B\n```\nMid\n```svg\n<svg viewBox=\"0 0 10 10\"></svg>\n```\nOutro\n";
    let segs = split_mermaid_blocks(md);
    assert!(needs_segments(&segs));
    assert_eq!(
        segs,
        vec![
            MarkdownSegment::Prose("Intro\n".into()),
            MarkdownSegment::Mermaid("flowchart TD\nA --> B\n".into()),
            MarkdownSegment::Prose("Mid\n".into()),
            MarkdownSegment::Svg("<svg viewBox=\"0 0 10 10\"></svg>\n".into()),
            MarkdownSegment::Prose("Outro\n".into()),
        ]
    );
    assert!(!needs_segments(&split_mermaid_blocks(
        "```svg\n<svg></svg>"
    )));
    assert!(!needs_segments(&split_mermaid_blocks(
        "````md\n```svg\n<svg></svg>\n```\n````\n"
    )));
    let ten = "```mermaid\nflowchart TD\nA --> B\n```\n```svg\n<svg></svg>\n```\n".repeat(5);
    assert_eq!(
        split_mermaid_blocks(&ten)
            .iter()
            .filter(|s| matches!(s, MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_)))
            .count(),
        MAX_DIAGRAMS_PER_MESSAGE
    );
}
