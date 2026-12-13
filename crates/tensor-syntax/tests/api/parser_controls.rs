//! Parser configuration, owned callbacks and refusal boundaries.
use std::ops::ControlFlow;
use tensor_syntax::{Language, ParseOptions, ParseState, Parser, Point, Range};

use super::{custom_decoding::Latin1, parser_for};

#[test]
fn public_reset_retains_language_windows_and_controls() {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut parser = parser_for(&Language::JSON);
    let window = Range {
        start_byte: 2,
        end_byte: 5,
        start_point: Point::new(0, 2),
        end_point: Point::new(0, 5),
    };
    parser.set_included_ranges(&[window]).unwrap();
    parser.set_timeout_micros(1_000_000);
    parser.set_cancellation_flag(Some(std::sync::Arc::clone(&flag)));
    parser.reset();
    assert_eq!(parser.language().unwrap().selection_name(), "json");
    assert_eq!(parser.included_ranges(), [window]);
    assert_eq!(parser.timeout_micros(), 1_000_000);
    let tree = parser.parse("xx[7]yy", None).unwrap();
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().byte_range(), 2..5);
    flag.store(1, std::sync::atomic::Ordering::Relaxed);
    assert!(parser.parse("xx[7]yy", Some(&tree)).is_none());
}

#[test]
fn public_cancellation_covers_acquisition_including_eof_and_keeps_old_tree() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let flag = std::sync::Arc::new(AtomicUsize::new(0));
    let mut parser = parser_for(&Language::JSON);
    parser.set_cancellation_flag(Some(std::sync::Arc::clone(&flag)));
    let old = parser.parse("[7]", None).unwrap();
    flag.store(1, Ordering::Relaxed);
    assert!(parser.parse("[7]", Some(&old)).is_none());
    assert!(parser.parse_utf16_le([91, 55, 93], Some(&old)).is_none());
    let mut calls = 0;
    assert!(
        parser
            .parse_with(
                |offset, _| {
                    calls += 1;
                    &b"[7]"[offset..]
                },
                None
            )
            .is_none()
    );
    assert_eq!(calls, 0, "cancelled input must not call the host");
    for at_eof in [false, true] {
        flag.store(0, Ordering::Relaxed);
        let mut read = |offset: usize, _: Point| {
            if offset == 0 {
                if !at_eof {
                    flag.store(1, Ordering::Relaxed);
                }
                &b"[7]"[..]
            } else {
                flag.store(1, Ordering::Relaxed);
                &b""[..]
            }
        };
        assert!(
            parser
                .parse_with_options(&mut read, Some(&old), None)
                .is_none()
        );
        for endian in [false, true] {
            flag.store(0, Ordering::Relaxed);
            let units: Vec<_> = "[7]"
                .encode_utf16()
                .map(|u| if endian { u.to_be() } else { u.to_le() })
                .collect();
            let mut read = |offset: usize, _: Point| {
                if !at_eof || offset != 0 {
                    flag.store(1, Ordering::Relaxed);
                }
                &units[offset / 2..]
            };
            let parsed = if endian {
                parser.parse_utf16_be_with_options(&mut read, Some(&old), None)
            } else {
                parser.parse_utf16_le_with_options(&mut read, Some(&old), None)
            };
            assert!(parsed.is_none());
        }
    }
    flag.store(0, Ordering::Relaxed);
    assert_eq!(old.root_node().to_sexp(), "(document (array (number)))");
    assert!(!parser.parse("[7]", Some(&old)).unwrap().has_error());
    parser.set_timeout_micros(5_000);
    let mut delayed_eof = |offset: usize, _: Point| {
        if offset == 0 {
            &b"[7]"[..]
        } else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            &b""[..]
        }
    };
    assert!(
        parser
            .parse_with_options(&mut delayed_eof, Some(&old), None)
            .is_none()
    );
}

#[test]
fn public_logger_is_retained_and_observes_the_invocation() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn assert_send_sync<T: Send + Sync>() {}
    // The reference `Parser` has no lifetime parameter; callers name it bare.
    assert_send_sync::<Parser>();
    let _ = Parser::new();
    let cancellation = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&events);
    // A valid owned, Send callback need not itself be Sync.
    let calls = std::cell::Cell::new(0);
    let mut parser = parser_for(&Language::JSON);
    parser.set_cancellation_flag(Some(Arc::clone(&cancellation)));
    parser.set_logger(Some(Box::new(move |_, _| {
        calls.set(calls.get() + 1);
        observed.store(calls.get(), Ordering::SeqCst);
    })));
    let _: Option<&Box<dyn FnMut(tensor_syntax::LogType, &str) + Send + '_>> = parser.logger();
    assert!(parser.logger().is_some());
    parser.reset();
    assert!(parser.logger().is_some());
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let shared = &parser;
            scope.spawn(move || assert!(shared.logger().is_some()));
        }
    });
    let mut parser = std::thread::scope(|scope| {
        scope
            .spawn(move || {
                assert!(!parser.parse("[7]", None).unwrap().has_error());
                parser
            })
            .join()
            .unwrap()
    });
    let count = events.load(Ordering::SeqCst);
    assert!(count > 0);
    parser.set_logger(None);
    assert!(parser.logger().is_none());
    assert!(!parser.parse("[8]", None).unwrap().has_error());
    assert_eq!(events.load(Ordering::SeqCst), count);
}

#[test]
fn parser_publication_logs_end_in_original_bytes() {
    use std::sync::{Arc, Mutex};

    let offsets = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&offsets);
    let mut parser = parser_for(&Language::RUST);
    parser.set_logger(Some(Box::new(move |_, message| {
        if let Some(byte) = message
            .strip_prefix("Publish byte=")
            .and_then(|tail| tail.split_whitespace().next())
            .and_then(|byte| byte.parse::<usize>().ok())
        {
            observed.lock().unwrap().push(byte);
        }
    })));
    let source = b"// \xff\n";
    let tree = parser.parse(source, None).unwrap();
    assert_eq!(tree.root_node().end_byte(), source.len());
    assert_eq!(offsets.lock().unwrap().last().copied(), Some(source.len()));
}

#[cfg(unix)]
#[test]
fn final_publication_cancellation_leaves_no_dot_graph() {
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut parser = parser_for(&Language::JSON);
    let flag = std::sync::Arc::new(AtomicUsize::new(0));
    parser.set_cancellation_flag(Some(std::sync::Arc::clone(&flag)));
    let parse = |parser: &mut Parser, cancel_at: Option<usize>| {
        let polls = std::sync::Arc::new(AtomicUsize::new(0));
        let observed = std::sync::Arc::clone(&polls);
        let stop = std::sync::Arc::clone(&flag);
        parser.set_logger(Some(Box::new(move |_, message| {
            if message.starts_with("Publish ") {
                let poll = observed.fetch_add(1, Ordering::Relaxed) + 1;
                if Some(poll) == cancel_at {
                    stop.store(1, Ordering::Relaxed);
                }
            }
        })));
        let accepted = parser.parse("[7]", None).is_some();
        (accepted, polls.load(Ordering::Relaxed))
    };
    let (accepted, last) = parse(&mut parser, None);
    assert!(accepted && last > 0);

    let mut capture = |cancel_at| {
        let (mut reader, writer) = std::io::pipe().unwrap();
        parser.print_dot_graphs(&writer);
        drop(writer);
        let output = std::thread::spawn(move || {
            let mut dot = String::new();
            reader.read_to_string(&mut dot).unwrap();
            dot
        });
        let (accepted, polls) = parse(&mut parser, cancel_at);
        parser.stop_printing_dot_graphs();
        assert_eq!(polls, last, "DOT must not change publication polls");
        (accepted, output.join().unwrap())
    };
    let (accepted, refused) = capture(Some(last));
    assert!(!accepted);
    assert_eq!(flag.swap(0, Ordering::Relaxed), 1);
    assert!(
        refused.is_empty(),
        "cancelled parse wrote {} DOT bytes",
        refused.len()
    );
    let (accepted, retry) = capture(None);
    assert!(accepted);
    assert!(retry.starts_with("digraph tree {") && retry.ends_with("}\n"));
}

#[test]
fn cancellation_flag_keeps_caller_identity_across_reset_and_language_selection() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let flag = std::sync::Arc::new(AtomicUsize::new(0));
    let mut parser = parser_for(&Language::JSON);
    parser.set_cancellation_flag(Some(std::sync::Arc::clone(&flag)));
    let same = parser.cancellation_flag().expect("the caller's flag");
    assert!(
        std::sync::Arc::ptr_eq(same, &flag),
        "the configured flag, not a copy"
    );
    parser.reset();
    assert!(std::sync::Arc::ptr_eq(
        parser.cancellation_flag().unwrap(),
        &flag
    ));
    parser.set_language(&Language::RUST).unwrap();
    assert!(std::sync::Arc::ptr_eq(
        parser.cancellation_flag().unwrap(),
        &flag
    ));
    parser.set_cancellation_flag(None);
    assert!(parser.cancellation_flag().is_none());
    flag.store(0, Ordering::Relaxed);
}

#[test]
fn parser_accepts_owned_callbacks_for_bytes_and_custom_encodings() {
    // Owned callbacks: the caller passes closures by value, including stateful
    // ones, and observes the flag through the same getter.
    let mut parser = parser_for(&Language::JSON);
    let mut calls = 0;
    let tree = parser
        .parse_with_options(
            |offset, _| {
                calls += 1;
                &b"[7]"[offset..]
            },
            None,
            None,
        )
        .expect("an owned callback parse");
    assert!(calls >= 2, "callback requested again for EOF");
    assert_eq!(tree.root_node().to_sexp(), "(document (array (number)))");
    let units: Vec<u16> = "[8]".encode_utf16().collect();
    for big_endian in [false, true] {
        let units: Vec<u16> = units
            .iter()
            .map(|&u| if big_endian { u.to_be() } else { u.to_le() })
            .collect();
        let parsed = if big_endian {
            parser.parse_utf16_be_with_options(|offset, _| &units[offset / 2..], None, None)
        } else {
            parser.parse_utf16_le_with_options(|offset, _| &units[offset / 2..], None, None)
        }
        .expect("an owned UTF-16 callback parse");
        assert_eq!(parsed.nodes_of_kind("number")[0].byte_range(), 2..4);
    }
    let latin = b"[9]";
    let decoded = parser
        .parse_custom_encoding::<Latin1, _, _>(|offset, _| &latin[offset..], None, None)
        .expect("an owned decoder callback parse");
    assert_eq!(decoded.nodes_of_kind("number")[0].byte_range(), 1..2);
    // An owned callback refuses the whole call once a notification is due.
    let source = format!("[{}]", ["7"; 200].join(","));
    let mut progress = |_: &ParseState| ControlFlow::Break(());
    assert!(
        parser
            .parse_with_options(
                |offset, _| &source.as_bytes()[offset..],
                None,
                Some(ParseOptions::new().progress_callback(&mut progress)),
            )
            .is_none()
    );
}

#[test]
fn retained_handles_keep_their_language_after_the_parser_is_dropped() {
    let mut parser = parser_for(&Language::JSON);
    let retained = parser.parse(r#"{"k": [1]}"#, None).unwrap();
    let sexp = retained.root_node().to_sexp();
    drop(parser);
    assert_eq!(retained.root_node().to_sexp(), sexp);
    assert_eq!(retained.query("((number) @n)").unwrap().len(), 1);
    let mut parser = parser_for(&Language::RUST);
    let rust = parser.parse("fn f() {}", None).unwrap();
    assert!(rust.query("(function_item) @f").is_ok());
    assert_eq!(retained.root_node().to_sexp(), sexp);
    assert_eq!(retained.nodes_of_kind("object")[0].kind(), "object");
}

#[test]
fn included_ranges_report_the_first_invalid_window() {
    // Reversed and unordered windows are refused before any parse, naming the
    // first offending window in caller original coordinates.
    let mut parser = parser_for(&Language::JSON);
    let window = |start_byte: usize, end_byte: usize| Range {
        start_byte,
        end_byte,
        start_point: Point::new(0, start_byte),
        end_point: Point::new(0, end_byte),
    };
    // The reference error shape is a tuple struct carrying the first bad index.
    let inverted = parser
        .set_included_ranges(&[window(5, 2)])
        .expect_err("inverted window is invalid");
    let tensor_syntax::IncludedRangesError(index) = inverted;
    assert_eq!(index, 0);
    let out_of_order = parser
        .set_included_ranges(&[window(4, 8), window(2, 4)])
        .expect_err("out-of-order window is invalid");
    let tensor_syntax::IncludedRangesError(index) = out_of_order;
    assert_eq!(index, 1);
    assert!(
        parser
            .set_included_ranges(&[window(2, 4), window(4, 6)])
            .is_ok()
    );
    assert_eq!(parser.included_ranges().len(), 2);
}
