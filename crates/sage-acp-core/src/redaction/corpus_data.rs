use super::{Case, Mode, Permission, Tail};

pub(super) const PUBLIC_BASE64_CASES: &[&str] = &[
    r#"{"payload":"aPCdEfGhIjKlMnOpQrStUvWxYz0123456789aBcDeFg="}"#,
    r#"{"image":"/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAA=="}"#,
    r#"{"image":"/9j/4AAQSkZJRgAB"}"#,
];

const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pass",
    "pwd",
    "secret",
    "secret_key",
    "token",
    "id_token",
    "api_token",
    "refresh-token",
    "session_token",
    "api-key",
    "api_key",
    "apikey",
    "access-token",
    "access_token",
    "accesstoken",
    "client-secret",
    "client_secret",
    "clientsecret",
    "authorization",
    "auth",
    "credential",
    "private-key",
    "private_key",
    "privatekey",
    "accesskey",
    "access_key",
    "aws_access_key_id",
    "aws_secret_access_key",
    "sessionid",
    "jsessionid",
];

pub(super) fn diagnostic_cases(check: impl FnOnce(&[Case<'_>])) {
    let oversized_payload = "A".repeat(8193);
    let oversized_then_credential =
        format!(r#"{{"image/png":"{oversized_payload}","message":"Bearer embedded-canary"}}"#);
    let invalid_aws_prefixes = "0AKIA".repeat(65_536);
    let large_image = format!(r#"{{"image/png": "{}"}}"#, "QUJD".repeat(3072));
    let large_mappings = format!(r#"{{"mappings": "{}"}}"#, "AAAA;".repeat(2048));
    let unfinished_public = format!(r#"{{"message": "{}"#, "ordinary ".repeat(1200));
    let oversized_secret = format!(
        r#"{{"message": "{} token=oversized-canary"}}"#,
        "ordinary ".repeat(1200)
    );
    let long_prose = format!(r"C:\a because {} regex \d failed", "prose".repeat(300));
    let spaced_path = format!(r"C:\Users\John{}Smith\.ssh\id", " ".repeat(2048));
    let over_budget_quote = format!("KEY=\"alpha beta {}\" denied", "x".repeat(1100));
    let attached_quote = format!("KEY=\"a\"{} denied", "rest".repeat(300));
    let repeated_quotes = "--password 'private ".repeat(4096);
    let many_gaps = r#"{"a":"b"},env:TOKEN=gap-canary,{"c":"d"},"#.repeat(4096);
    let many_credentials = format!(
        "[{}]",
        [r#"{"user":"bob","token":"canary"}"#; 4096].join(",")
    );
    #[rustfmt::skip]
    let cases: &[Case<'_>] = &[
        ("ls /home/alice token=abc; echo ./done", &["/home/alice", "abc"], &["echo ./done"], Tail::All, Permission::Hide, &[(Mode::Prose, &["abc"], &["ls /home/alice", "echo ./done"])]),
        ("re-run /review", &["/review"], &["re-run"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["re-run /review"])]),
        ("(/review).", &["/review"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["(/review)."])]),
        ("/home/u/x", &["/home/u/x"], &[], Tail::All, Permission::Hide, &[(Mode::Diagnostic, &["/home/u/x"], &["[path]"]), (Mode::Prose, &[], &["/home/u/x"])]),
        ("/Users", &["/Users"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["/Users"])]),
        ("x=/home", &["/home"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["x=/home"])]),
        (&oversized_then_credential, &["embedded-canary"], &[&oversized_payload], Tail::All, Permission::Show, &[]),
        ("ls /home/alice && echo ./done", &["/home/alice"], &["&& echo ./done"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["ls /home/alice && echo ./done"])]),
        ("x=1&password=canary", &["canary"], &[], Tail::All, Permission::Show, &[]),
        ("https://host/?x=1&password=canary", &["canary"], &[], Tail::All, Permission::Show, &[]),
        (&invalid_aws_prefixes, &[], &[&invalid_aws_prefixes], Tail::All, Permission::SummaryTooLong, &[]),
        (&oversized_secret, &["oversized-canary"], &["ordinary"], Tail::Except(&[Mode::CommandOutput, Mode::Permission]), Permission::SummaryHidden, &[]),
        (r#"{"message":"code=ordinary"}"#, &[], &["code=ordinary"], Tail::All, Permission::Show, &[(Mode::Diagnostic, &["ordinary"], &["message", "[redacted]"])]),
        ("toolu_01Q5Yh6Tz8aN3v9W2b7K4s1D", &[], &["toolu_01Q5Yh6Tz8aN3v9W2b7K4s1D"], Tail::All, Permission::Show, &[]),
        ("session:42a6de0a-bc19-4fea-9036-3ac79cebb954", &[], &["[redacted]"], Tail::All, Permission::Show, &[]),
        ("omp:session/42a6de0a/tool/17", &[], &["omp:session/42a6de0a/tool/17"], Tail::All, Permission::Show, &[]),
        ("-user-action", &[], &["[redacted]"], Tail::All, Permission::Show, &[]),
        ("tokens/1234", &[], &["tokens/1234"], Tail::All, Permission::Show, &[]),
        ("ASIAIOSFODNN7EXAMPLE", &["ASIAIOSFODNN7EXAMPLE"], &[], Tail::All, Permission::Show, &[]),
        ("akiaiosfodnn7example", &[], &["akiaiosfodnn7example"], Tail::All, Permission::Show, &[]),
        ("AKIAABC", &[], &["AKIAABC"], Tail::All, Permission::Show, &[]),
        ("AKIAIOSFODNN7EXAMPLE0", &[], &["AKIAIOSFODNN7EXAMPLE0"], Tail::All, Permission::Show, &[]),
        (&large_image, &[], &[&large_image], Tail::All, Permission::Show, &[]),
        (&large_mappings, &[], &[&large_mappings], Tail::All, Permission::Show, &[]),
        (&unfinished_public, &[], &[&unfinished_public], Tail::All, Permission::Hide, &[]),
        ("your home /Users/jane is ready", &["/Users/jane"], &["your home", "is ready"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["your home /Users/jane is ready"])]),
        ("https://host/callback?code=query-canary&state=state-canary", &[], &["https://host/callback?code=query-canary&state=state-canary"], Tail::All, Permission::Show, &[(Mode::Diagnostic, &["query-canary", "state-canary"], &["https://host/callback", "[redacted]"])]),
        ("https://host/file?sig=signature-canary", &["signature-canary"], &["[redacted]"], Tail::All, Permission::Show, &[]),
        ("https://host/file?X-Amz-Signature=signature-canary", &["signature-canary"], &["[redacted]"], Tail::All, Permission::Show, &[]),
        ("left == right", &[], &["left == right"], Tail::All, Permission::Show, &[]),
        ("=ordinary", &[], &["=ordinary"], Tail::All, Permission::Show, &[]),
        ("code = ordinary", &[], &["code = ordinary"], Tail::All, Permission::Show, &[]),
        ("TOKEN2=abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("GOOGLE_CREDENTIALS_JSON=x", &["x"], &[], Tail::All, Permission::Show, &[]),
        ("passwordhash=x", &["x"], &[], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},password=x,{"c":"d"}"#, &["x"], &[r#""a":"b""#, r#""c":"d""#], Tail::All, Permission::Show, &[(Mode::Prose, &["x"], &[r#""a":"b""#, "[redacted]"]), (Mode::CommandOutput, &["x"], &[r#""a":"b""#, "[redacted]"]), (Mode::Permission, &["x"], &[r#""a":"b""#, "[redacted]"])]),
        (r#"{"a":"b"},env:TOKEN=abc,{"c":"d"}"#, &["abc"], &[r#""a":"b""#, r#""c":"d""#], Tail::All, Permission::Show, &[(Mode::Prose, &["abc"], &[r#""a":"b""#, "[redacted]"]), (Mode::CommandOutput, &["abc"], &[r#""a":"b""#, "[redacted]"]), (Mode::Permission, &["abc"], &[r#""a":"b""#, "[redacted]"])]),
        (r#"{"a":"b"},KEY = "private multi word""#, &["private multi word"], &[r#""a":"b""#, "KEY ="], Tail::All, Permission::Show, &[(Mode::Permission, &["private multi word"], &[r#""a":"b""#, "[redacted]"])]),
        ("password=alpha,beta", &["alpha", "beta"], &[], Tail::All, Permission::Show, &[]),
        ("password=alpha]beta", &["alpha", "beta"], &[], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},password=alpha,"tail-canary""#, &["alpha", "tail-canary"], &[r#""a":"b""#], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},password=x,"c":"d""#, &["x"], &[r#""a":"b""#, r#""c":"d""#], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},password='first tail-canary' failed"#, &["first", "tail-canary"], &[r#""a":"b""#, "failed"], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},Authorization:Bearer bearer-canary failed"#, &["bearer-canary"], &[r#""a":"b""#, "failed"], Tail::All, Permission::Show, &[]),
        (r#"{"a":"b"},password={"c":"d"}"#, &[r#"{"c":"d"}"#], &[r#""a":"b""#], Tail::All, Permission::Show, &[]),
        (r#"{"files":{"/home/alice/.ssh/private_key":"denied"}}"#, &["/home/alice/.ssh/private_key"], &["files"], Tail::All, Permission::Hide, &[(Mode::Prose, &["/home/alice/.ssh/private_key"], &["[redacted]"]), (Mode::CommandOutput, &["/home/alice/.ssh/private_key"], &["[redacted]"])]),
        (r#"token:{"value":"abc"}"#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#"{"msg":"{\"token\":\"abc\"}"}"#, &["abc"], &["msg", "token"], Tail::All, Permission::Show, &[(Mode::Prose, &["abc"], &["msg", "[redacted]"]), (Mode::CommandOutput, &["abc"], &["msg", "[redacted]"]), (Mode::Permission, &["abc"], &["msg", "[redacted]"])]),
        (r#"{"user":"bob","pass":"hunter2"}"#, &["hunter2"], &["bob", "pass"], Tail::All, Permission::Show, &[(Mode::Prose, &["hunter2"], &["bob", "[redacted]"]), (Mode::CommandOutput, &["hunter2"], &["bob", "[redacted]"]), (Mode::Permission, &["hunter2"], &["bob", "[redacted]"])]),
        (r"C:\a because regex \d failed", &[r"C:\a"], &[r"because regex \d failed"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r"C:\a because regex \d failed"])]),
        (r#""token":"abc""#, &["abc"], &[r#""token":[redacted]"#], Tail::All, Permission::Show, &[(Mode::Prose, &["abc"], &["[redacted]"]), (Mode::CommandOutput, &["abc"], &["[redacted]"]), (Mode::Permission, &["abc"], &["[redacted]"])]),
        (r#"{"user":"bob","token":"abc"}"#, &["abc"], &["bob", "\"user\""], Tail::All, Permission::Show, &[]),
        (r#"{"error":{"message":"x","authorization":"Bearer abc"}}"#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#""headers":{"Authorization":"Bearer abc"}"#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#"{"token":"abc","user":"bob","password":"xyz","count":3}"#, &["abc", "xyz"], &["bob", "\"user\"", "\"count\":3"], Tail::All, Permission::Show, &[]),
        (r#"{"credentials":{"user":"canary-user","password":"canary-password"},"count":3}"#, &["canary-user", "canary-password"], &["\"count\":3"], Tail::All, Permission::Show, &[]),
        (r#"{"tokens":3,"credentials":["canary-one","canary-two"],"count":4}"#, &["canary-one", "canary-two"], &["\"count\":4"], Tail::All, Permission::Show, &[]),
        (r#"{"path":"C:\\private\\file","token":"canary-token"}"#, &["C:\\\\private\\\\file", "canary-token"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &["canary-token"], &[r#""path":"C:\\private\\file""#])]),
        (r#"{"user":"Bob Smith","token":"canary"}"#, &["canary"], &["Bob Smith", "\"user\""], Tail::All, Permission::Show, &[]),
        (r#"{"token":"abc","url":"https://user:secret@host/"}"#, &["abc", "user:secret"], &[], Tail::All, Permission::Show, &[]),
        (r#"{"to\u006ben":"canary"}"#, &["canary"], &[], Tail::All, Permission::Show, &[]),
        (r#"{\"token\":\"prefix\\\"tail-canary\"}"#, &["tail-canary", "prefix"], &[], Tail::All, Permission::Show, &[]),
        (r"C:\Users\John Paul Smith\.ssh\id failed", &["John", "Paul", "Smith"], &["failed"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r"C:\Users\John Paul Smith\.ssh\id failed"])]),
        ("Proxy-Authorization: Basic abc", &["abc"], &["Authorization"], Tail::All, Permission::Show, &[(Mode::Permission, &["abc"], &["[redacted]"])]),
        ("X-Auth-Token: abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#""credentials":"abc""#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("Cookie: abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("--password 'it's secret' denied", &[], &["--password [redacted] denied"], Tail::All, Permission::Hide, &[]),
        ("--password 'it's secret never closed", &[], &["--password [redacted]"], Tail::LeadingOnly, Permission::Show, &[]),
        (r"Cannot open C:\a\b because C:\c is locked", &["C:\\a\\b", "C:\\c"], &["Cannot open", "because", "is locked"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r"Cannot open C:\a\b because C:\c is locked"])]),
        (r"C:\Users\John Smith failed", &["John", "Smith"], &["failed"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r"C:\Users\John Smith failed"]), (Mode::CommandOutput, &["John", "Smith", "failed"], &[])]),
        ("spring.datasource.password=hunter2", &["hunter2"], &[], Tail::All, Permission::Show, &[]),
        ("key[0]=abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("api.key=abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("Authorization :  private-token", &["private-token"], &["Authorization"], Tail::All, Permission::Show, &[]),
        (r#"{"Authorization": "Basic dXNlcjpwYXNz"}"#, &["dXNlcjpwYXNz"], &["Authorization"], Tail::All, Permission::Show, &[(Mode::Permission, &["dXNlcjpwYXNz"], &["[redacted]"])]),
        (r#""x-api-key": "abc""#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("password: hunter2", &["hunter2"], &[], Tail::All, Permission::Show, &[]),
        ("--token:abc", &["abc"], &[], Tail::All, Permission::Show, &[]),
        ("curl -d @/home/u/secret", &["/home/u/secret"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["curl -d @/home/u/secret"])]),
        ("config:/home/u/x", &["/home/u/x"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["config:/home/u/x"])]),
        ("https://user:secret@host/", &["user:secret"], &[], Tail::All, Permission::Show, &[]),
        (r"C:\Users\John Smith\.ssh\id", &["John", "Smith"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r"C:\Users\John Smith\.ssh\id"])]),
        ("--password 'hunter2 rejected; it isn't valid", &["hunter2"], &["--password"], Tail::LeadingOnly, Permission::Show, &[]),
        (r#"error: expected "KEY=" but got "x""#, &[], &["error: expected \"KEY=\" but got \"x\""], Tail::All, Permission::Show, &[(Mode::Permission, &[], &["error: expected", "but got", "x"])]),
        (r#"Bearer ""secret"#, &[], &["Bearer [redacted]"], Tail::All, Permission::Show, &[]),
        (r#"KEY="a"rest"#, &["rest"], &[], Tail::All, Permission::Show, &[]),
        ("sk-private-token", &["private-token", "sk-private-token"], &[], Tail::All, Permission::Show, &[]),
        ("--token = abc", &["abc"], &["--token"], Tail::All, Permission::Show, &[]),
        ("--password 'private multi word ' denied", &["private multi word"], &["denied", "--password"], Tail::All, Permission::Show, &[]),
        (r#""password"="abc""#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#""[{\"token\":\"canary\"}]""#, &["canary"], &[], Tail::All, Permission::Show, &[]),
        (r#"{\"message\":\"Bearer canary\"}"#, &["canary"], &["Bearer"], Tail::All, Permission::Show, &[]),
        (r#"{"files":{"/home/alice/project/config.toml":"permission denied"}}"#, &["/home/alice/project/config.toml"], &["denied", "permission denied"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &["/home/alice/project/config.toml", "permission denied"]), (Mode::CommandOutput, &["/home/alice/project/config.toml"], &["[redacted]"])]),
        (r#"{"user":"bob","token" : "canary"}"#, &["canary"], &["bob", "\"user\""], Tail::All, Permission::Show, &[]),
        (r#"{"token":"abc","url":"https:\/\/alice:canary@host\/"}"#, &["abc", "alice:canary", "canary"], &[], Tail::All, Permission::Show, &[]),
        ("Bearer\r\rprivate-token", &["private-token"], &["Bearer"], Tail::All, Permission::Show, &[]),
        ("Authorization: Basic dXNlcjpwYXNz", &["dXNlcjpwYXNz"], &["Authorization"], Tail::All, Permission::Show, &[(Mode::Permission, &["dXNlcjpwYXNz"], &["[redacted]"])]),
        ("Authorization:Basic dXNlcjpwYXNz", &["dXNlcjpwYXNz"], &[], Tail::All, Permission::Show, &[]),
        ("Authorization: Digest username=\"private multi word\" denied", &["private multi word"], &["denied", "Authorization"], Tail::All, Permission::Show, &[(Mode::CommandOutput, &["private multi word"], &["Authorization", "[redacted]"]), (Mode::Permission, &["private multi word"], &["[redacted]"])]),
        ("aUtHoRiZaTiOn:  bAsIc  private-token", &["private-token"], &[], Tail::All, Permission::Show, &[]),
        ("Authorization=Basic private-token", &["private-token"], &[], Tail::All, Permission::Show, &[]),
        ("Bearer:  private-token", &["private-token"], &[], Tail::All, Permission::Show, &[]),
        ("Bearer\u{2003}\u{2003}private-token", &["private-token"], &["Bearer"], Tail::All, Permission::Show, &[]),
        ("Bearer \"private multi word\" denied", &["private multi word"], &["denied", "Bearer"], Tail::All, Permission::Show, &[]),
        ("Authorization:  private-token", &["private-token"], &["Authorization"], Tail::All, Permission::Show, &[(Mode::Permission, &["private-token"], &["[redacted]"])]),
        ("Authorization: \"Bearer private token\" denied", &["private token"], &["denied", "Authorization"], Tail::All, Permission::Show, &[(Mode::CommandOutput, &["private token"], &["Authorization", "[redacted]"]), (Mode::Permission, &["private token"], &["denied", "[redacted]"])]),
        ("Bearer:'private multi word' denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        ("--token  private-token denied", &["private-token"], &["denied", "--token"], Tail::All, Permission::Show, &[]),
        ("--token=\"private multi word\" denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        ("KEY=\"private multi word\" denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        ("--token=' private multi word' denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        ("KEY=  \"private multi word\" denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        ("KEY = \"private multi word\" denied", &["private multi word"], &["denied"], Tail::All, Permission::Show, &[]),
        (r#"--secret "private \"multi\" word" denied"#, &[], &["--secret [redacted] denied"], Tail::All, Permission::Show, &[]),
        ("--secret \"private\nmulti word\" denied", &[], &["--secret [redacted] denied"], Tail::All, Permission::Show, &[]),
        (r#""Bearer private-token""#, &["private-token"], &["Bearer"], Tail::All, Permission::Show, &[(Mode::CommandOutput, &["private-token"], &["[redacted]"]), (Mode::Permission, &["private-token"], &["[redacted]"])]),
        (r#""failed Bearer private-token""#, &["private-token"], &["failed", "Bearer"], Tail::All, Permission::SummaryHidden, &[]),
        (r#""Authorization: private-token""#, &["private-token"], &["Authorization"], Tail::All, Permission::Show, &[(Mode::Prose, &["private-token"], &["[redacted]"]), (Mode::CommandOutput, &["private-token"], &["[redacted]"]), (Mode::Permission, &["private-token"], &["[redacted]"])]),
        (r#""failed --token private-token""#, &["private-token"], &["failed", "--token"], Tail::All, Permission::SummaryHidden, &[]),
        (r#""message": "Incorrect API key provided: sk-abc. You can find help.""#, &["abc"], &[], Tail::All, Permission::Show, &[]),
        (r#""File not found: /home/u/x""#, &["/home/u/x"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r#""File not found: /home/u/x""#])]),
        (r#""/home/u/x: permission denied; retry later""#, &["/home/u/x"], &["denied", "permission denied"], Tail::All, Permission::Hide, &[(Mode::CommandOutput, &["/home/u/x"], &["[redacted]"]), (Mode::Prose, &[], &["/home/u/x: permission denied; retry later"])]),
        (r#""Unexpected sk-abc. Retry later"#, &["abc"], &[], Tail::All, Permission::Hide, &[]),
        (r#""File /home/u/x\" Retry later"#, &["/home/u/x"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r#""File /home/u/x\" Retry later"#])]),
        (r#""C:\" Retry later"#, &[], &["\"[path]\" Retry later"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[r#""C:\" Retry later"#]), (Mode::CommandOutput, &[], &["[redacted]", "Retry later"])]),
        (r#""Invalid KEY=private-token; retry later""#, &["private-token"], &[], Tail::All, Permission::Show, &[]),
        (r#""KEY='private multi word' denied""#, &["private multi word"], &["denied"], Tail::All, Permission::SummaryHidden, &[]),
        (r#"Bearer "private-token retry later"#, &["private-token"], &["Bearer"], Tail::DiagnosticOnly, Permission::Hide, &[]),
        ("Bearer private\u{0000}token", &["private\u{0000}token"], &["Bearer"], Tail::All, Permission::SummaryUndisplayable, &[]),
        ("Bearer\u{000b}\u{000c}private-token", &["private-token"], &["Bearer"], Tail::All, Permission::Show, &[]),
        ("risk-free task-runner disk-full", &[], &["risk-free task-runner disk-full"], Tail::All, Permission::Show, &[]),
        (&long_prose, &[r"C:\a"], &[r"because", r"regex \d failed"], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[long_prose.as_str()])]),
        (&spaced_path, &["John", "Smith"], &[], Tail::All, Permission::Hide, &[(Mode::Prose, &[], &[spaced_path.as_str()])]),
        (&over_budget_quote, &["alpha beta", "xxxxxxxx"], &[], Tail::LeadingOnly, Permission::Show, &[]),
        (&attached_quote, &["rest"], &[], Tail::LeadingOnly, Permission::Show, &[]),
        (&repeated_quotes, &["private"], &["--password"], Tail::LeadingOnly, Permission::SummaryTooLong, &[]),
        (&many_gaps, &["gap-canary"], &[r#""a":"b""#, r#""c":"d""#], Tail::All, Permission::SummaryTooLong, &[(Mode::Prose, &["gap-canary"], &[r#""a":"b""#, "[redacted]"]), (Mode::CommandOutput, &["gap-canary"], &[r#""a":"b""#, "[redacted]"]), (Mode::Permission, &["gap-canary"], &[r#""a":"b""#, "[redacted]"])]),
        (&many_credentials, &["canary"], &["bob"], Tail::All, Permission::SummaryTooLong, &[]),
    ];
    let mut generated = Vec::new();
    for key in SECRET_KEYS {
        for input in [
            format!("--{key} generated-canary"),
            format!("{key}:generated-canary"),
            format!(r#"{{"{key}":"generated-canary"}}"#),
        ] {
            generated.push((input, Tail::All));
        }
    }
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
        "EC PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
    ] {
        let begin = format!("-----BEGIN {label}-----\ngenerated-canary\n");
        let end = format!("-----END {label}-----");
        let padding = "x".repeat(2048);
        generated.extend([
            (format!("{begin}{end}"), Tail::All),
            (
                format!("{begin}-----END MISMATCH PRIVATE KEY-----"),
                Tail::LeadingOnly,
            ),
            (format!("{begin}{padding}{end}"), Tail::LeadingOnly),
            (begin, Tail::LeadingOnly),
        ]);
    }
    let mut all = cases.to_vec();
    for (input, keeps_tail) in &generated {
        all.push((
            input.as_str(),
            &["generated-canary"],
            &["[redacted]"],
            *keeps_tail,
            Permission::Show,
            &[],
        ));
    }
    check(&all);
}
