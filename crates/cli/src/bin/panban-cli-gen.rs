#![forbid(unsafe_code)]

use clap::ValueEnum;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let kind = arguments.next().unwrap_or_default();
    let mut stdout = std::io::stdout().lock();
    match kind.as_str() {
        "completions" => {
            let shell = clap_complete::Shell::from_str(
                arguments.next().unwrap_or_default().as_str(),
                true,
            )?;
            panban_cli::write_completions(shell, &mut stdout);
        }
        "manpage" => panban_cli::write_manpage(&mut stdout)?,
        _ => return Err("usage: panban-cli-gen completions <bash|zsh|fish> | manpage".into()),
    }
    Ok(())
}
