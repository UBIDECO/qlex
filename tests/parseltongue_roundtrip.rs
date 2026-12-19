#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::sync::Mutex;

use amplify::io::Cursor;
use qlex::{Config, Decoder, LangName, Lexer, MAX_TOKEN_LEN, TokenBuf, Version};

#[test]
fn fixed_buffer_roundtrip_checks_ascii_header_before_writing() {
    static BUF: Mutex<TokenBuf> = Mutex::new([0; MAX_TOKEN_LEN]);
    let mut buf = BUF.lock().unwrap();
    let config = Config {
        name: LangName::try_from_str("c++").unwrap(),
        version: Version::new(1, 2, 3),
        whitespace: Default::default(),
        strings: Default::default(),
        comments: Default::default(),
    };
    let source = "λ_2\t+= 1\n".as_bytes();
    let mut binary = [0; 64];
    let mut restored = [0; 64];
    let lexer = Lexer::new(config).unwrap();
    let len = lexer
        .lex(Cursor::new(source), Cursor::new(&mut binary[..]), &mut buf, NonZeroU32::MIN, |d| {
            panic!("{d:?}")
        })
        .unwrap() as usize;
    assert!(binary.starts_with(b"\x03c++\x01\0\x02\0\x03\0"));

    let decoder = Decoder::new(lexer.into_config()).unwrap();
    let n = decoder
        .decode(
            Cursor::new(&binary[..len]),
            Cursor::new(&mut restored[..]),
            &mut buf,
        )
        .unwrap();
    assert_eq!(&restored[..n as usize], source);

    for invalid in [b' ', b'\n', 0x7f, 0xff] {
        binary[1] = invalid;
        restored.fill(0);
        assert!(
            decoder
                .decode(&binary[..len], &mut restored[..], &mut buf)
                .is_err()
        );
        assert_eq!(restored, [0; 64]);
    }
}

#[cfg(feature = "cli")]
mod cli {
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{self, Command};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use qlex::MAX_TOKEN_LEN;

    const CONFIG: &str = include_str!("../example/parseltongue.toml");
    const HEADER: &[u8] = b"\x0cParselTongue\x01\0\0\0\0\0";

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("qlex-test-{}-{id}", process::id()));
            fs::create_dir(&path).unwrap();
            let fixture = Self(path);
            fixture.write("lang.toml", CONFIG);
            fixture
        }

        fn write(&self, name: &str, data: impl AsRef<[u8]>) {
            fs::write(self.0.join(name), data).unwrap();
        }

        fn read(&self, name: &str) -> Vec<u8> {
            fs::read(self.0.join(name)).unwrap()
        }

        fn run(&self, args: &[&str], expected_code: i32) -> String {
            let output = Command::new(env!("CARGO_BIN_EXE_qlex"))
                .current_dir(&self.0)
                .env_remove("CLICOLOR_FORCE")
                .args(args)
                .output()
                .unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(
                output.status.code(),
                Some(expected_code),
                "{args:?} {stderr}"
            );
            assert_eq!(stderr.is_empty(), expected_code == 0, "{args:?} {stderr}");
            stderr
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn file_roundtrip_normalizes_whitespace_and_reencodes_identically() {
        let dir = Fixture::new();
        dir.write(
            "input.pt",
            concat!(
                "λ_1  \t = 'x'--note\n\r",
                "--- doc\r",
                "a+-{--doc--}b{-comment-}\"a\\\"b\"`raw`\n",
                "\"\"\"\n     one\n\t\ttwo\"\"\"",
            ),
        );
        dir.run(&["lex", "-c", "lang.toml", "input.pt", "-o", "out.qlex"], 0);
        let binary = dir.read("out.qlex");
        assert!(binary.starts_with(HEADER));
        assert!(binary[HEADER.len()..].starts_with(b"\x10\x04\xce\xbb_1\x42\x07"));

        dir.run(
            &[
                "decode",
                "--config",
                "lang.toml",
                "out.qlex",
                "--output",
                "restored.pt",
            ],
            0,
        );
        assert_eq!(
            dir.read("restored.pt"),
            concat!(
                "λ_1       = 'x'--note\n",
                "--- doc\n",
                "a+-{--doc--}b{-comment-}\"a\\\"b\"`raw`\n",
                "\"\"\"\none\n   two\"\"\"",
            )
            .as_bytes()
        );
        dir.run(&["lex", "-c", "lang.toml", "restored.pt"], 0);
        assert_eq!(dir.read("restored.pt.qlex"), binary);
    }

    #[test]
    fn maximum_comment_and_twenty_bit_string_share_the_token_buffer() {
        let dir = Fixture::new();
        let payload = "x".repeat(MAX_TOKEN_LEN);
        let source = format!("--{payload}\n\"\"\"{}\"\"\"", &payload[1..]);
        dir.write("large.pt", &source);
        dir.run(&["lex", "-c", "lang.toml", "large.pt"], 0);
        let binary = dir.read("large.pt.qlex");
        let tokens = &binary[HEADER.len()..];
        assert!(tokens.starts_with(&[0x31, 0, 0, 0x10]));
        assert!(tokens[4 + MAX_TOKEN_LEN..].starts_with(&[0x41, 1, 0x52, 0xff, 0xff, 0x0f]));
        dir.run(
            &["decode", "-c", "lang.toml", "large.pt.qlex", "-o", "out.pt"],
            0,
        );
        assert_eq!(dir.read("out.pt"), source.as_bytes());

        dir.write("large.pt", format!("--{payload}x"));
        let error = dir.run(&["lex", "-c", "lang.toml", "large.pt"], 1);
        assert!(error.contains("1048576"), "{error}");
        assert_eq!(dir.read("large.pt.qlex"), binary);
    }

    #[test]
    fn invalid_paths_and_options_fail_before_creating_output() {
        let dir = Fixture::new();
        dir.write("input.pt", "x");
        for command in ["lex", "decode"] {
            let error = dir.run(
                &[command, "-c", "lang.toml", "input.pt", "-o", "out.bin"],
                1,
            );
            assert!(error.contains(".qlex"), "{error}");
        }
        assert!(!dir.0.join("out.bin").exists());
        dir.run(&["decode", "-c", "lang.toml", "input.qlex"], 2);
        dir.run(&["lex", "input.pt"], 2);
        dir.run(&["lex", "-c", "lang.toml", "missing.pt"], 1);
        assert!(!dir.0.join("missing.pt.qlex").exists());
    }

    #[test]
    fn successful_conversion_replaces_only_regular_files() {
        let dir = Fixture::new();
        dir.write("input.pt", "x");
        dir.write("out.qlex", "previous output");
        let lex = ["lex", "-c", "lang.toml", "input.pt", "-o", "out.qlex"];
        dir.run(&lex, 0);
        assert_eq!(dir.read("out.qlex"), [HEADER, b"\x10\x01x"].concat());

        fs::create_dir(dir.0.join("folder.qlex")).unwrap();
        dir.run(
            &["lex", "-c", "lang.toml", "input.pt", "-o", "folder.qlex"],
            1,
        );
        assert!(dir.0.join("folder.qlex").is_dir());

        #[cfg(unix)]
        {
            let link = dir.0.join("link.qlex");
            std::os::unix::fs::symlink("out.qlex", &link).unwrap();
            dir.run(
                &["lex", "-c", "lang.toml", "input.pt", "-o", "link.qlex"],
                1,
            );
            assert!(link.is_symlink());
        }
    }

    #[test]
    fn malformed_or_inconsistent_config_is_rejected() {
        let dir = Fixture::new();
        dir.write("input.pt", "x");
        for config in [
            String::from("name = "),
            CONFIG.replace("ParselTongue", "bad name"),
            CONFIG.replace("20bit", "24bit"),
        ] {
            dir.write("lang.toml", config);
            dir.run(&["lex", "-c", "lang.toml", "input.pt"], 1);
            assert!(!dir.0.join("input.pt.qlex").exists());
        }
        dir.write("lang.toml", CONFIG.replace("id = 1", "id = 0"));
        let stderr = dir.run(&["lex", "-c", "lang.toml", "input.pt"], 1);
        assert!(stderr.contains("string rules `double` and `single` must have different IDs"));
        assert!(!dir.0.join("input.pt.qlex").exists());
    }

    #[test]
    fn source_diagnostics_render_original_lines_columns_and_display_widths() {
        let dir = Fixture::new();
        dir.write("bad.pt", "valid\r\n\t漢e\u{301} 'a''x' 'bad\n{-- unclosed");
        dir.write("bad.pt.qlex", "preserve");
        let stderr = dir.run(&["lex", "-c", "lang.toml", "bad.pt"], 1);
        assert_eq!(
            stderr,
            concat!(
                "error: consecutive `single` string literals are not allowed\n",
                " --> bad.pt:2:9\n",
                "  |\n",
                "2 |     漢e\u{301} 'a''x' 'bad\n",
                "  |            ^^^\n\n",
                "error: `single` string literals cannot contain line breaks\n",
                " --> bad.pt:2:17\n",
                "  |\n",
                "2 |     漢e\u{301} 'a''x' 'bad\n",
                "  |                    ^\n\n",
                "error: unterminated multi-line documentation comment\n",
                " --> bad.pt:3:1\n",
                "  |\n",
                "3 | {-- unclosed\n",
                "  | ^^^\n\n",
                "qlex: scan complete, 3 errors found\n",
            )
        );
        assert_eq!(dir.read("bad.pt.qlex"), b"preserve");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }

    #[test]
    fn errors_use_configured_string_names_even_for_sparse_ids() {
        let dir = Fixture::new();
        let config = CONFIG.replace(
            "single = { id = 0, delim = \"'\", limit = \"8bit\"",
            "quoted_text = { id = 15, delim = \"'\", limit = 3",
        );
        dir.write("lang.toml", config);
        dir.write("bad.pt", "'a''b' 'bad\n'long' 'ok");
        let stderr = dir.run(&["lex", "-c", "lang.toml", "bad.pt"], 1);
        let messages: Vec<_> = stderr.lines().filter(|s| s.starts_with("error: ")).collect();
        assert_eq!(
            messages,
            [
                "error: consecutive `quoted_text` string literals are not allowed",
                "error: `quoted_text` string literals cannot contain line breaks",
                "error: `quoted_text` string literal exceeds the limit of 3 bytes",
                "error: unterminated `quoted_text` string literal",
            ]
        );

        let decode = ["decode", "-c", "lang.toml", "bad.qlex", "-o", "out.pt"];
        for (record, expected) in [
            (
                &[0x5f, 1, b'a', 0x5f, 1, b'b'][..],
                "consecutive `quoted_text` string literals are not allowed",
            ),
            (
                &[0x5f, 4],
                "decoded `quoted_text` string literal exceeds the limit of 3 bytes (found 4 bytes)",
            ),
            (&[0x5f, 1, b'\n'], "invalid `quoted_text` string literal (contains a line break)"),
            (&[0x50], ".qlex stream uses a string rule missing from the configuration"),
            (&[0xff], ".qlex stream contains an unknown token"),
        ] {
            dir.write("bad.qlex", [HEADER, record].concat());
            assert_eq!(dir.run(&decode, 1), format!("qlex: {expected}\n"));
        }
    }

    #[test]
    fn diagnostic_colors_preserve_text_and_caret_alignment() {
        let dir = Fixture::new();
        dir.write("bad.pt", "\t漢 'a''b'\n'bad\n");
        let args = ["lex", "-c", "lang.toml", "bad.pt"];
        let plain = dir.run(&args, 1);
        assert!(!plain.contains('\x1b'));
        assert_eq!(dir.run(&["--color", "never", "lex", "-c", "lang.toml", "bad.pt"], 1), plain);

        let colored = dir.run(&["lex", "-c", "lang.toml", "bad.pt", "--color=always"], 1);
        assert!(colored.starts_with("\x1b[1m\x1b[91merror\x1b[0m\x1b[1m: "));
        assert!(colored.contains("\x1b[94m--> \x1b[0mbad.pt:1:7"));
        assert!(colored.contains("\x1b[94m1\x1b[0m"));
        assert!(colored.contains("\x1b[94m|\x1b[0m"));
        assert!(colored.contains("\x1b[91m^^^\x1b[0m"));
        assert!(colored.ends_with("scan complete, 2 errors found\x1b[0m\n"));
        let stripped = ["\x1b[1m", "\x1b[91m", "\x1b[94m", "\x1b[0m"]
            .into_iter()
            .fold(colored, |text, code| text.replace(code, ""));
        assert_eq!(stripped, plain);
    }

    #[test]
    fn one_error_summary_distinguishes_a_complete_scan_from_the_error_limit() {
        let dir = Fixture::new();
        dir.write("bad.pt", "'a''b'\nvalid trailing input\n");
        let complete = dir.run(&["lex", "-c", "lang.toml", "bad.pt"], 1);
        assert!(complete.ends_with("qlex: scan complete, 1 error found\n"));

        let limited = dir.run(&["lex", "-c", "lang.toml", "bad.pt", "--max-errors", "1"], 1);
        assert!(limited.ends_with("qlex: aborting after 1 error (error limit reached)\n"));
    }

    #[test]
    fn source_error_limit_is_positive_and_exclusive_to_lex() {
        let dir = Fixture::new();
        dir.write("bad.pt", "'bad\n".repeat(25));
        for (args, expected) in
            [(&[][..], 20), (&["--max-errors", "1"][..], 1), (&["--max-errors", "2"][..], 2)]
        {
            let mut cmd = vec!["lex", "-c", "lang.toml", "bad.pt"];
            cmd.extend_from_slice(args);
            let stderr = dir.run(&cmd, 1);
            assert_eq!(stderr.matches("error: ").count(), expected);
            assert!(stderr.contains(&format!(" --> bad.pt:{expected}:5")));
            assert!(stderr.ends_with("(error limit reached)\n"));
        }
        dir.run(&["lex", "-c", "lang.toml", "bad.pt", "--max-errors", "0"], 2);
        dir.run(&["decode", "-c", "lang.toml", "file.qlex", "-o", "out", "--max-errors", "2"], 2);
        assert!(!dir.0.join("bad.pt.qlex").exists());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn malformed_bytes_and_long_lines_have_bounded_excerpts() {
        let dir = Fixture::new();
        let mut src = vec![b'a'; 16384];
        src.extend_from_slice(b"\n\xff\x1b 'a''b'");
        dir.write("bad.pt", src);
        let stderr = dir.run(&["lex", "-c", "lang.toml", "bad.pt"], 1);
        assert!(stderr.contains(" --> bad.pt:1:256"));
        assert!(stderr.contains(" --> bad.pt:2:1"));
        assert!(stderr.contains(" --> bad.pt:2:7"));
        assert!(stderr.contains("2 | �\\u{1b} 'a''b'"));
        assert!(!stderr.contains('\x1b'));
        assert!(stderr.len() < 1024);
    }

    #[test]
    fn failed_streams_leave_no_partial_files_or_damaged_inputs() {
        let dir = Fixture::new();
        dir.write("bad.pt", format!("{}'unfinished", "a ".repeat(8192)));
        let error = dir.run(&["lex", "-c", "lang.toml", "bad.pt"], 1);
        assert!(error.contains("unterminated"), "{error}");
        assert!(!dir.0.join("bad.pt.qlex").exists());

        let mut wire = HEADER.to_vec();
        wire.extend_from_slice(&[0x42, 1, 0x42, 2]);
        dir.write("bad.qlex", &wire);
        let decode = ["decode", "-c", "lang.toml", "bad.qlex", "-o", "out.pt"];
        let error = dir.run(&decode, 1);
        assert!(error.contains("consecutive"), "{error}");
        assert!(!dir.0.join("out.pt").exists());

        dir.write("out.pt", "preserve");
        dir.write("bad.qlex", &wire[..wire.len() - 1]);
        dir.run(&decode, 1);
        assert_eq!(dir.read("out.pt"), b"preserve");
        dir.write("bad.qlex", HEADER);
        for output in ["./bad.qlex", "lang.toml"] {
            dir.run(&["decode", "-c", "lang.toml", "bad.qlex", "-o", output], 1);
        }
        assert_eq!(dir.read("bad.qlex"), HEADER);
        assert_eq!(dir.read("lang.toml"), CONFIG.as_bytes());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 4);
    }
}
