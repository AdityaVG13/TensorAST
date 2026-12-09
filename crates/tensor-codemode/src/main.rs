//! Line-oriented `CodeMode` adapter. One request in, one JSON result out.
use std::io::{self, BufRead, Write};

fn main() -> io::Result<()> {
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let result = tensor_codemode::execute(&line);
        writeln!(stdout, "{result}")?;
        stdout.flush()?;
    }
    Ok(())
}
