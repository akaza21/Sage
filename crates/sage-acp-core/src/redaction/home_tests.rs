use super::*;

fn shorten(home: &str, text: &str) -> String {
    HomePrefix::new(home).unwrap().shorten(text).into_owned()
}

#[test]
fn windows_home_is_shortened_case_and_separator_insensitively() {
    let home = r"C:\Users\alice";
    for (input, expected) in [
        (r"see C:\Users\alice\proj\x.rs now", r"see ~\proj\x.rs now"),
        (r"see c:\users\ALICE\proj", r"see ~\proj"),
        ("see C:/Users/alice/proj", "see ~/proj"),
        (r#"path = "C:\\Users\\alice\\proj""#, r#"path = "~\\proj""#),
        (r"(C:\Users\alice)", "(~)"),
        (r"home is C:\Users\alice.", "home is ~."),
        ("file:///C:/Users/alice/proj/x.rs", "~/proj/x.rs"),
    ] {
        assert_eq!(shorten(home, input), expected, "{input}");
    }
}

#[test]
fn home_name_with_spaces_is_matched_exactly() {
    assert_eq!(
        shorten(
            r"C:\Users\Alice Smith\",
            r"in C:\Users\Alice Smith\a b\c.rs"
        ),
        r"in ~\a b\c.rs"
    );
    assert_eq!(
        shorten("/Users/Alice Smith", "open /Users/Alice Smith/a b/c"),
        "open ~/a b/c"
    );
    assert_eq!(
        shorten("/Users/Alice Smith", "open /Users/Alice Smithers/c"),
        "open /Users/Alice Smithers/c"
    );
}

#[test]
fn posix_home_is_shortened_only_as_a_whole_rooted_prefix() {
    let home = "/home/alice";
    for (input, expected) in [
        ("cd /home/alice/src && ls", "cd ~/src && ls"),
        ("`/home/alice/src`", "`~/src`"),
        ("[x](/home/alice/a.rs:3)", "[x](~/a.rs:3)"),
        ("file:///home/alice/a.png", "~/a.png"),
        ("/home/alice2/src", "/home/alice2/src"),
        ("/home/alice.bak/src", "/home/alice.bak/src"),
        ("/mnt/home/alice/src", "/mnt/home/alice/src"),
        ("/HOME/alice/src", "/HOME/alice/src"),
        (r"/home/alice\x", r"/home/alice\x"),
        ("/home/bob/src /srv/data", "/home/bob/src /srv/data"),
        ("a /home/alice b /home/alice/c", "a ~ b ~/c"),
    ] {
        assert_eq!(shorten(home, input), expected, "{input}");
    }
}

#[test]
fn roots_relative_and_unc_paths_are_not_homes() {
    for home in [
        "",
        "/",
        "//",
        r"C:\",
        "C:/",
        "home/alice",
        "~",
        r"\\server\share\alice",
        r"\\?\UNC\server\share\alice",
        r"\\?\C:\",
    ] {
        assert_eq!(HomePrefix::new(home), None, "{home}");
    }
}

#[test]
fn verbatim_windows_home_is_read_in_its_ordinary_form() {
    let home = HomePrefix::new(r"\\?\C:\Users\alice").unwrap();
    assert_eq!(home, HomePrefix::new(r"C:\Users\alice").unwrap());
    assert_eq!(
        home.shorten(r"see C:\Users\alice\proj\x.rs"),
        r"see ~\proj\x.rs"
    );
    assert_eq!(
        home.expand(r"~\proj\x.rs"),
        Some(PathBuf::from(r"C:\Users\alice\proj\x.rs"))
    );
}

#[test]
fn sibling_folders_sharing_the_home_name_are_left_whole() {
    for (home, separator) in [("/home/alice", "/"), (r"C:\Users\alice", r"\")] {
        let prefix = HomePrefix::new(home).unwrap();
        for ending in ["+backup", "@old", ",v2", ")x", ".d", "."] {
            let text = format!("open {home}{ending}{separator}x.rs now");
            assert_eq!(prefix.shorten(&text), text);
        }
        for (text, expected) in [
            (format!("({home}), then"), "(~), then"),
            (format!("\"{home}\"."), "\"~\"."),
            (format!("**{home}**"), "**~**"),
        ] {
            assert_eq!(prefix.shorten(&text), expected, "{text}");
        }
    }
}

#[test]
fn siblings_whose_names_continue_past_a_space_are_left_whole() {
    for (home, separator) in [(r"C:\Users\Alice", r"\"), ("/home/alice", "/")] {
        let name = home.rsplit(['/', '\\']).next().unwrap();
        let prefix = HomePrefix::new(home)
            .unwrap()
            .with_siblings([format!("{name} Smith").as_str(), &format!("{name}2")]);
        for text in [
            format!("open {home} Smith{separator}file.rs now"),
            format!("`{home} Smith{separator}file.rs`"),
            format!("open {home} Smith now"),
            format!("open \"{home} Smith\" now"),
        ] {
            assert_eq!(prefix.shorten(&text), text, "{text}");
        }
        for (rest, expected) in [
            ("` is home", "`~` is home"),
            (", then", "`~, then"),
            ("\nSmith/x", "`~\nSmith/x"),
            (" and opened main.rs", "`~ and opened main.rs"),
            (" Smithson/x", "`~ Smithson/x"),
        ] {
            assert_eq!(prefix.shorten(&format!("`{home}{rest}")), expected);
        }
    }
}

#[test]
fn shortened_paths_expand_back_under_the_home_folder() {
    let posix = HomePrefix::new("/home/alice/").unwrap();
    assert_eq!(
        posix.expand("~/proj/a.rs"),
        Some(PathBuf::from("/home/alice/proj/a.rs"))
    );
    assert_eq!(posix.expand("~"), Some(PathBuf::from("/home/alice")));
    assert_eq!(posix.expand(r"~\proj"), None);
    assert_eq!(posix.expand("~bob/proj"), None);
    assert_eq!(posix.expand("proj/a.rs"), None);
    for home in [r"C:\Users\alice", "C:/Users/alice/"] {
        let windows = HomePrefix::new(home).unwrap();
        for shortened in [r"~\proj\x.rs", "~/proj/x.rs", r"~/proj\x.rs"] {
            assert_eq!(
                windows.expand(shortened),
                Some(PathBuf::from(r"C:\Users\alice\proj\x.rs")),
                "{home} {shortened}"
            );
        }
        assert_eq!(windows.expand("~"), Some(PathBuf::from(r"C:\Users\alice")));
    }
}
