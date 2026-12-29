//! Wanders around for a while and watches for signs that something is wrong.
use crate::client::{Client, Res};
use ruanti_game::{Button, GameEvent, Input};
use ruanti_types::{BS, PointedThing};
use std::collections::BTreeMap;

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Memory of this process as the system reports it, or "?". On a Mac the resident size leaves out
/// what is compressed, so ask for the footprint there.
fn memory() -> String {
    let pid = std::process::id().to_string();
    let (program, arguments) = if cfg!(target_os = "macos") {
        ("top", vec!["-l", "1", "-pid", &pid, "-stats", "mem"])
    } else {
        ("ps", vec!["-o", "rss=", "-p", &pid])
    };
    let output = std::process::Command::new(program).args(arguments).output();
    let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.split_whitespace().last().unwrap_or("?").to_owned()
}

pub fn run(c: &mut Client, seconds: u64) -> Res<()> {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let start = c.now().as_secs_f32();
    let mut minute = 0;
    let mut teleports: BTreeMap<&str, u32> = BTreeMap::new();
    let (mut distance, mut deaths, mut stuck) = (0.0, 0, 0);
    let mut last = c.game().player.position();
    let mut since_death = 1000;
    println!("{:>6} {:>8} {:>7} {:>8} {:>7}", "time", "memory", "blocks", "objects", "moved");
    while c.now().as_secs_f32() - start < seconds as f32 {
        // A new idea every second or so: mostly walking, sometimes digging or looking.
        let mut input = Input { up: 1.0, ..Default::default() };
        let pitch = [0.0, 20.0, 50.0, 80.0][dice.below(4) as usize];
        let yaw = c.game().player.yaw + dice.below(121) as f32 - 60.0;
        c.game().look(yaw.rem_euclid(360.0), pitch);
        input.jump = dice.below(3) > 0;
        input.sneak = dice.below(12) == 0;
        input.right = f32::from(dice.below(6) == 0);
        if dice.below(5) == 0 {
            input.up = 0.0;
            input.dig = Button { down: true, pressed: true, released: false };
        }
        if dice.below(9) == 0 {
            input.place = Button { down: true, pressed: true, released: false };
        }
        input.hotbar_step = dice.below(3) as i32 - 1;
        c.input = input;
        c.events.clear();
        let before = c.game().player.position();
        c.run(0.5 + dice.below(10) as f32 / 10.0)?;
        since_death += 1;

        let after = c.game().player.position();
        let moved = after.distance(before) / BS;
        distance += moved;
        if input.up > 0.0 && moved < 0.05 {
            stuck += 1;
            let yaw = c.game().player.yaw + 120.0;
            c.game().look(yaw % 360.0, 0.0);
        }
        for e in &c.events {
            if let GameEvent::Teleported = e {
                let kind = if since_death < 5 { "after respawn" } else { "while walking" };
                *teleports.entry(kind).or_default() += 1;
            }
        }
        if c.game().forms.open.is_some() && !c.game().is_dead() {
            c.game().send_fields([("quit".into(), "true".into())]);
            c.game().close_form();
        }
        if c.game().is_dead() {
            deaths += 1;
            since_death = 0;
            c.run(1.0)?;
            c.game().send_fields([("quit".into(), "true".into())]);
            c.game().close_form();
            c.until("being alive again", 10.0, |c| !c.game().is_dead())?;
        }
        let time = c.now().as_secs_f32() - start;
        if time >= minute as f32 * 30.0 {
            minute += 1;
            let g = c.game();
            let moved = g.player.position().distance(last) / BS;
            last = g.player.position();
            let (blocks, objects) = (g.map.len(), g.objects.len());
            let pointed = !matches!(g.pointed, PointedThing::Nothing);
            println!(
                "{time:>5.0}s {:>8} {blocks:>7} {objects:>8} {moved:>7.1} {}",
                memory(),
                if pointed { "" } else { "(points at nothing)" }
            );
        }
    }
    println!("walked {distance:.0} nodes, died {deaths} times, stuck {stuck} times");
    println!("moved by the server: {teleports:?}");
    Ok(())
}
