#[cfg(fairplay_backend)]
mod helper {
    use std::path::PathBuf;
    use std::sync::Arc;

    use vleer_fairplay::{NoPrompt, Prompt};

    struct Stderr;

    impl Prompt for Stderr {
        fn verification_code(&self, title: &str, message: &str) -> Option<String> {
            eprintln!("apple wants a code: {title}: {message}");
            None
        }
        fn dialog(&self, title: &str, message: &str, buttons: &[String]) -> Option<usize> {
            eprintln!("apple dialog: {title}: {message} {buttons:?}");
            None
        }
    }

    pub fn main() {
        tracing_subscriber_init();
        let mut args = std::env::args().skip(1);
        let dir = PathBuf::from(
            args.next()
                .expect("usage: vleer-fairplay <data dir> <command> [args]"),
        );
        let command = args.next().unwrap_or_default();
        let rest: Vec<String> = args.collect();
        let run = || -> Result<(), vleer_fairplay::Error> {
            let dir = vleer_fairplay::prepare(&dir)?;
            match command.as_str() {
                "stage" => {}
                _ => {
                    let engine = vleer_fairplay::open(&dir, Arc::new(Stderr) as Arc<dyn Prompt>)?;
                    match command.as_str() {
                        "open" => println!("signed in: {}", engine.signed_in()),
                        "tokens" => {
                            let tokens = engine.tokens()?;
                            println!(
                                "storefront {} token {} bytes",
                                tokens.storefront,
                                tokens.music_token.len()
                            );
                        }
                        "renew" => {
                            let tokens = engine.renew_tokens()?;
                            println!(
                                "storefront {} token {} bytes",
                                tokens.storefront,
                                tokens.music_token.len()
                            );
                        }
                        "playlist" => {
                            let adam: u64 = rest[0].parse().expect("track id");
                            println!("{}", engine.playlist(adam)?);
                            println!("downloads allowed: {}", engine.downloads_allowed());
                        }
                        other => eprintln!("unknown command {other}"),
                    }
                }
            }
            Ok(())
        };
        let _no_prompt: Option<NoPrompt> = None;
        if let Err(error) = run() {
            eprintln!("error: {error}");
            std::process::exit(1);
        }
    }

    fn tracing_subscriber_init() {
        let filter = if std::env::var("VLEER_FAIRPLAY_LOG").is_ok() {
            "trace"
        } else {
            "warn"
        };
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .try_init();
    }
}

fn main() {
    #[cfg(fairplay_backend)]
    helper::main();
    #[cfg(not(fairplay_backend))]
    eprintln!("Apple Music playback needs linux or android on a 64-bit intel, amd or arm chip");
}
