use crate::cli::CreateKeyArgs;
use crate::file_ops::write_to_file;
use anyhow::Context;
use console::style;
use zeroize::Zeroizing;

pub fn run(crt_args: CreateKeyArgs) -> anyhow::Result<()> {
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut key[..]).context("Could not generate an AES key")?;

    write_to_file(&crt_args.output, &[&key[..]])?;

    println!(
        "{} AES key generated and saved to {}",
        style("✓").green().bold(),
        style(&crt_args.output).bold(),
    );
    eprintln!(
        "{}",
        style(
            "⚠  Save this key securely — if you lose it, you won't be able to decrypt your files!"
        )
        .red()
        .bold(),
    );
    Ok(())
}
