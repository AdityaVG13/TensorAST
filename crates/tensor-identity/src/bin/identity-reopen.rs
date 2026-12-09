//! Reopen one committed identity root in its own process and print facts.
//! Usage: `identity-reopen DIR 64-HEX-DIGEST`.

use std::process::ExitCode;
use tensor_identity::Index;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(directory), Some(hex), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: identity-reopen DIR 64-HEX-DIGEST");
        return ExitCode::from(2);
    };
    let Some(digest) = parse(&hex) else {
        eprintln!("digest must be 64 hexadecimal characters");
        return ExitCode::from(2);
    };
    match Index::open(directory, digest) {
        Ok(index) => {
            println!(
                "language={} file={} epoch={} orbits={} relations={} worldlines={} ambiguities={}",
                index.language(),
                index.file(),
                index.epoch(),
                index.orbits().len(),
                index.relations().len(),
                index.worldlines().len(),
                index.ambiguities().len()
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn parse(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (slot, pair) in out.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        *slot = u8::from_str_radix(core::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}
