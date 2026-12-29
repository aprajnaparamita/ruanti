//! Plays on a real server without a screen and checks the result against what the server says.
//!
//! ```text
//! ruanti-bot ADDRESS NAME [--password P] [--loss PERCENT] [--only TEST] [--no-remote-media]
//!     [--workers] [--pause SECONDS] [--save-media FOLDER]
//!     [--headless-soak SECONDS] [--verbose]
//! ```
//!
//! `--workers` decodes blocks late and out of order, as the workers of the browser do.
//!
//! `--save-media` leaves the server's files as the `remote_media` of a web server.
//!
//! The scenario needs a server with `testmod`, which `server.sh` starts; names have to begin
//! with `bot`. The soak works with any server. Only use it on servers of your own.
mod client;
mod http;
mod scenario;
mod soak;

use client::{Client, MemoryCache, Options, Res, WARNINGS};
use ruanti_game::Settings;
use std::path::PathBuf;

struct Arguments {
    options: Options,
    soak: Option<u64>,
    only: Option<String>,
    save_media: Option<PathBuf>,
    verbose: bool,
}

fn arguments() -> Res<Arguments> {
    let mut positional = Vec::new();
    let (mut password, mut loss, mut soak, mut only) = (String::from("test"), 0, None, None);
    let (mut verbose, mut workers) = (false, false);
    let (mut pause, mut save_media) = (1.0, None);
    let mut settings = Settings::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match &*arg {
            "--password" => password = value()?,
            "--loss" => loss = value()?.parse()?,
            "--headless-soak" => soak = Some(value()?.parse()?),
            "--only" => only = Some(value()?),
            "--no-remote-media" => settings.enable_remote_media = false,
            "--save-media" => save_media = Some(PathBuf::from(value()?)),
            "--pause" => pause = value()?.parse()?,
            "--workers" => workers = true,
            "--verbose" => verbose = true,
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}").into()),
            _ => positional.push(arg),
        }
    }
    let [address, name] =
        <[String; 2]>::try_from(positional).map_err(|_| "usage: ruanti-bot ADDRESS NAME")?;
    let cache = MemoryCache::default();
    let options = Options { address, name, password, loss, settings, cache, workers, pause };
    Ok(Arguments { options, soak, only, save_media, verbose })
}

fn print_traffic(c: &Client) {
    println!("\nreceived:");
    for (command, count) in &c.received {
        let name = ruanti_net::command::to_client::name(*command).unwrap_or("?");
        println!("  {count:6} {name}");
    }
    println!("sent:");
    for (name, count) in &c.sent {
        println!("  {count:6} {name}");
    }
    if let Some(game) = &c.game {
        let s = &game.stats;
        println!("unreadable packets: {}, unknown: {:x?}", s.broken, s.unknown_commands);
    }
    println!("downloads over HTTP: {}", c.downloads);
    println!("{}", c.network_stats());
}

fn print_warnings() {
    if let Ok(warnings) = WARNINGS.lock() {
        println!("different warnings: {}", warnings.len());
        for (text, count) in warnings.iter().take(40) {
            println!("  {count:5} {text}");
        }
    }
}

fn main() {
    match play() {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(e) => {
            print_warnings();
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    }
}

fn play() -> Res<bool> {
    let Arguments { options, soak, only, save_media, verbose } = arguments()?;
    client::start_logging(verbose);
    if let Some(seconds) = soak {
        let mut c = Client::join(&options)?;
        println!("joined after {:.1} s", c.now().as_secs_f32());
        let result = soak::run(&mut c, seconds);
        print_traffic(&c);
        print_warnings();
        result?;
        c.leave()?;
        return Ok(true);
    }
    let mut report = scenario::Report { passed: Vec::new(), failed: Vec::new() };
    let mut c = scenario::run(&options, only.as_deref(), &mut report)?;
    print_traffic(&c);
    if let Some(folder) = save_media {
        options.cache.save(&folder)?;
    }
    if only.as_deref().is_none_or(|o| o == "rejoin") {
        report.add("leave, rejoin and be kicked", scenario::rejoin(&options, c));
    } else {
        c.leave()?;
    }
    print_warnings();
    println!("\n{} passed, {} failed {:?}", report.passed.len(), report.failed.len(), report.failed);
    Ok(report.failed.is_empty())
}
