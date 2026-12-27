"""Exercise the live remote_mining method with scripted world and packet sinks.

Vanilla reference: MultiPlayerGameMode.startDestroyBlock/continueDestroyBlock/stopDestroyBlock,
and the crack stages they tell ClientLevel.destroyBlockProgress (`client_break_progress`).
The first_person parity harness separately checks consecutive instant breaks
against the pinned client; this fixture catches drift in the multiplayer path.
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


def method(source, name):
    # A method moved out of game.rs keeps its file's visibility; the fixture pastes it private.
    plain = f"fn {name}("
    start = source.index(plain)
    opening = source.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


@unittest.skipUnless(shutil.which("rustc"), "requires Rust")
class RemoteMiningTests(unittest.TestCase):
    def test_break_timing_and_packets(self):
        remote = ROOT / "crates/sunrise-client/src/game/network/remote"
        use = (remote / "use.rs").read_text(encoding="utf-8")
        scoring = method(use, "best_mining_slot")
        selecting = method(use, "select_mining_tool")
        breaking = method(use, "remote_mining")
        stopping = method((remote / "break_prediction.rs").read_text(encoding="utf-8"), "stop_remote_mining")
        hooks = ROOT / "crates/sunrise-client/src/game/native_hooks/client_break_progress.rs"
        staging = method(hooks.read_text(encoding="utf-8"), "native_local_break_progress")
        source = "\n".join((selecting, breaking, stopping, staging))
        fixture = r'''
#![allow(dead_code)]
#[derive(Clone, Copy)]
struct Hit { pos: [i32; 3], face: u8 }
/// The held stack: `ItemStack.item`, which the debug-stick check reads.
#[derive(Clone, Copy)]
struct Stack { item: &'static str, count: u32, damage: u32, wear: u32, speed: f32, correct: bool }
type BlockStateId = u32;
mod sunrise_client { pub mod actions { pub enum Action { Sneak } } }
SCORING
// Display-only crack state is covered by the client crack integration tests.
struct Mining { pos: [i32; 3], progress: f32, per_tick: f32, ticks: u32, crack: Option<()> }
#[derive(Default)]
struct Remote { destroy_delay: u32, destroying: Option<([i32; 3], u8, f32)>, destroying_item: String, is_destroying: bool }
struct Ground { on_ground: bool }
struct Player { ground: Ground }
#[derive(Clone)]
struct Sounds { hit: String, volume: f32, pitch: f32 }
#[derive(Clone)]
struct Facts { hardness: f32, name: String, requires_tool: bool, sounds: Sounds }
struct Resources { facts: Facts, speed: f32, auto_tool: bool, tool_allows_creative: bool }
struct Items<'a>(&'a Resources);
impl Items<'_> {
    fn get(&self, id: &str) -> Option<()> {
        (id == "auto_tool_bridge:enabled" && self.0.auto_tool).then_some(())
    }
    fn mining_damage(&self, stack: &Stack) -> Option<u32> { Some(stack.wear) }
    fn mining_damage_capacity(&self, _: &Stack) -> u32 { 100 }
    fn mining_speed(&self, stack: Option<&Stack>, _: &str) -> f32 {
        stack.map_or(self.0.speed, |tool| tool.speed)
    }
    fn correct_for_drops(&self, stack: Option<&Stack>, _: &str) -> bool {
        stack.is_some_and(|tool| tool.correct)
    }
    fn can_destroy_block(&self, _: Option<&Stack>, creative: bool) -> bool {
        !creative || self.0.tool_allows_creative
    }
}
impl Resources {
    fn facts(&self) -> &Self { self }
    fn items(&self) -> Items<'_> { Items(self) }
    fn get(&self, _: u32) -> &Facts { &self.facts }
    fn is_air(&self, state: u32) -> bool { state == 0 }
}
#[derive(Default)]
struct World { broken: Vec<[i32; 3]> }
impl World {
    fn block(&self, x: i32, y: i32, z: i32) -> u32 {
        u32::from(!self.broken.contains(&[x, y, z]))
    }
}
struct Audio { played: Vec<String> }
impl Audio {
    fn play(&mut self, name: &str, _: Option<[f64; 3]>, _: f32, _: f32) {
        self.played.push(name.to_string());
    }
}
mod play {
    #[derive(Debug, PartialEq)]
    pub struct PlayerAction {
        pub action: u8, pub pos: [i32; 3], pub direction: u8, pub sequence: i32,
    }
}
enum S { PlayerAction(play::PlayerAction) }
fn face_direction(face: u8) -> u8 { face }
struct Game {
    remote: Option<Remote>, mining: Option<Mining>, creative: bool,
    world: World, res: Resources, player: Option<Player>, audio: Audio,
    hit: Hit, sequence: i32, packets: Vec<play::PlayerAction>, restricted: bool,
    veto: bool,
    integrated: Option<()>, published: bool, sneak: bool, sneak_pressed: bool, mode: u8,
    selected: usize, inventory: [Option<Stack>; 10],
    carried: Vec<(usize, usize)>, // slot and number of actions already sent
    /// The cracks told mods (`client_break_progress`): breaker, position and stage.
    cracks: std::cell::RefCell<Vec<(i32, [i32; 3], i32)>>,
}
impl Game {
    // No display subscribers in this packet/gameplay fixture.
    fn set_client_mining(&mut self, mining: Option<Mining>) { self.mining = mining; }
    fn main_hand_key(&self) -> String {
        self.held().map_or_else(String::new, |stack| format!("{}:{}", stack.item, stack.damage))
    }
    fn same_destroying_item(&self, began: &String) -> bool { *began == self.main_hand_key() }
    fn reset_attack_strength(&mut self) {}
    fn own_entity_id(&self) -> i32 { 7 }
    fn native_client_break_progress(&self, breaker: i32, pos: [i32; 3], progress: i32) {
        self.cracks.borrow_mut().push((breaker, pos, progress));
    }
    fn told(&self) -> Vec<i32> {
        self.cracks.borrow_mut().drain(..).map(|(breaker, pos, stage)| {
            assert_eq!((breaker, pos), (7, self.hit.pos), "the player's own crack on its block");
            stage
        }).collect()
    }
    fn new(hardness: f32, speed: f32, creative: bool) -> Self {
        Self {
            remote: Some(Remote::default()), mining: None, creative,
            world: World::default(),
            res: Resources { facts: Facts { hardness, name: "block".into(),
                requires_tool: false, sounds: Sounds { hit: "hit".into(), volume: 1.0, pitch: 1.0 } }, speed, auto_tool: false, tool_allows_creative: true },
            player: Some(Player { ground: Ground { on_ground: true } }),
            audio: Audio { played: Vec::new() },
            hit: Hit { pos: [0, 64, 0], face: 1 }, sequence: 0, packets: vec![],
            integrated: None, published: false, sneak: false, sneak_pressed: false, mode: 0,
            selected: 0, inventory: [None; 10], carried: vec![],
            restricted: false, veto: false, cracks: Default::default(),
        }
    }
    fn pick(&self) -> Option<Hit> { Some(self.hit) }
    fn held(&self) -> Option<&Stack> { self.inventory[self.selected].as_ref() }
    fn is_published(&self) -> bool { self.published }
    fn mode_id(&self) -> u8 { self.mode }
    fn remote_shift_down(&self) -> bool { self.sneak }
    fn held_mapping(&self, _: sunrise_client::actions::Action) -> bool { self.sneak_pressed }
    fn select_hotbar_slot(&mut self, slot: u8) -> Result<(), ()> {
        assert!(slot < 9);
        self.selected = slot.into();
        Ok(())
    }
    fn remote_send_carried(&mut self) { self.carried.push((self.selected, self.packets.len())); }
    // Player.blockActionRestricted: adventure without a can_break item.
    fn remote_break_restricted(&self, _: [i32; 3]) -> bool { self.restricted }
    fn veto_mining_prediction(&self, _: [i32; 3], _: u8, _: bool, _: f32) -> bool {
        self.veto
    }
    // Game::destroy_progress (hand.rs) for a harvestable block on the ground.
    fn destroy_progress(&self, _: [i32; 3]) -> f32 {
        self.res.items().mining_speed(self.held(), "block") / self.res.facts.hardness / 30.0
    }
    fn next_sequence(&mut self) -> i32 { self.sequence += 1; self.sequence }
    fn predict_break(&mut self, pos: [i32; 3], _: u32, _: i32) { self.world.broken.push(pos); }
    fn send(&mut self, S::PlayerAction(packet): S) { self.packets.push(packet); }
    fn crack_particle(&mut self, _: [i32; 3], _: u8, _: u32) {}
    // RedStoneOreBlock.attack's dust (sculk.rs): no particles in this fixture.
    fn redstone_ore_particles(&mut self, _: [i32; 3]) {}
    // ClientLevel.addBreakingBlockEffects: the hit sound once, when the dig
    // starts; the server's level events play it while the block is mined.
    fn breaking_block_effects(&mut self, _: [i32; 3], _: u8, play_sound: bool) {
        if play_sound {
            self.audio.play("hit", None, 1.0, 1.0);
        }
    }
    // Tutorial.onDestroyBlock (tutorial.rs): the hints play no part in mining.
    fn tutorial_destroy<T>(&mut self, _: T, _: f32) {}
METHOD
}
fn auto_tool_game() -> Game {
    let mut game = Game::new(1.0, 1.0, false);
    game.integrated = Some(());
    game.res.auto_tool = true;
    game.res.facts.requires_tool = true;
    game.selected = 3;
    let pick = Stack { item: "iron_pickaxe", count: 1, damage: 0, wear: 1, speed: 15.0, correct: true };
    game.inventory[1] = Some(Stack { speed: 40.0, correct: false, ..pick });
    game.inventory[2] = Some(Stack { speed: 40.0, damage: 99, ..pick });
    game.inventory[4] = Some(pick);
    // Custom tools may cost multiple durability points per block.
    game.inventory[6] = Some(Stack { speed: 35.0, damage: 97, wear: 3, ..pick });
    game.inventory[9] = Some(Stack { speed: 40.0, ..pick });
    game
}
fn main() {
    // A canceled start cannot leave a different tool selected or send a slot packet.
    let mut game = auto_tool_game();
    game.veto = true;
    assert!(!game.remote_mining(true));
    assert_eq!(game.selected, 3);
    assert!(game.carried.is_empty() && game.packets.is_empty());
    game.veto = false;
    assert!(game.remote_mining(true));
    assert_eq!(game.selected, 4);
    assert_eq!(game.carried, [(4, 0)], "send tool before START");
    assert_eq!(game.packets[0].action, 0);
    assert_eq!(game.remote.as_ref().unwrap().destroying_item, "iron_pickaxe:0");
    // A faster tool appearing mid-dig must not change the running target.
    game.inventory[5] = Some(Stack { speed: 50.0, ..game.inventory[4].unwrap() });
    game.remote_mining(false);
    assert!(game.world.broken.is_empty());
    game.remote_mining(false);
    assert_eq!(game.world.broken, [game.hit.pos]);
    assert_eq!(game.selected, 4);
    assert_eq!(game.carried, [(4, 0)]);
    assert_eq!(game.packets[1].action, 3);

    // A refused switch to a new block preserves the previous dig and its tool.
    let mut game = auto_tool_game();
    game.remote_mining(true);
    let before = game.remote.as_ref().unwrap().destroying;
    game.hit.pos[0] += 1;
    game.inventory[5] = Some(Stack { speed: 50.0, ..game.inventory[4].unwrap() });
    game.veto = true;
    assert!(!game.remote_mining(false));
    assert_eq!(game.selected, 4);
    assert_eq!(game.carried, [(4, 0)]);
    assert_eq!(game.packets.len(), 1);
    assert_eq!(game.remote.as_ref().unwrap().destroying, before);

    let mut game = auto_tool_game();
    game.inventory[6].as_mut().unwrap().damage = 96;
    game.remote_mining(true);
    assert_eq!(game.carried, [(6, 0)], "one point will remain after the hit");
    assert_eq!(game.world.broken, [game.hit.pos]);

    for case in 0..9 {
        let mut game = auto_tool_game();
        match case {
            0 => game.integrated = None,
            1 => game.published = true,
            2 => game.sneak = true,
            3 => game.mode = 2,
            4 => game.res.auto_tool = false,
            5 => game.creative = true,
            6 => game.restricted = true,
            7 => game.sneak_pressed = true,
            _ => game.inventory[3] = Some(Stack {
                item: "minecraft:debug_stick", speed: 1.0, correct: false,
                ..game.inventory[4].unwrap()
            }),
        }
        game.remote_mining(true);
        assert_eq!(game.selected, 3, "manual selection in case {case}");
        assert!(game.carried.is_empty());
    }

    let mut game = Game::new(1.0, 1.0, false);
    game.veto = true;
    assert!(!game.remote_mining(true));
    assert!(game.packets.is_empty());
    assert!(game.mining.is_none());
    game.veto = false;
    assert!(game.remote_mining(true));
    let before = game.remote.as_ref().unwrap().destroying;
    game.veto = true;
    assert!(!game.remote_mining(false));
    assert_eq!(game.remote.as_ref().unwrap().destroying, before);
    assert!(game.remote.as_ref().unwrap().is_destroying);
    assert!(game.stop_remote_mining());
    assert!(!game.stop_remote_mining());
    assert_eq!(game.packets.iter().map(|p| p.action).collect::<Vec<_>>(), [0, 2]);
    // The start tells -1 (no progress yet), a vetoed tick tells nothing, and the stop tells -1
    // once: a dig that is not running has nothing to stop.
    assert_eq!(game.told(), [-1, -1]);

    // Zero-hardness blocks and a tool fast enough to break in one tick.
    for (hardness, speed) in [(0.0, 1.0), (0.5, 15.0), (0.5, 30.0)] {
        let mut game = Game::new(hardness, speed, false);
        for tick in 0..8 {
            game.hit.pos[0] = tick;
            game.remote_mining(tick == 0);
            assert_eq!(game.world.broken.len(), tick as usize + 1,
                "instant break must happen every held tick");
            let remote = game.remote.as_ref().unwrap();
            assert_eq!(remote.destroy_delay, 0);
            assert!(remote.destroying.is_none());
            assert!(game.mining.is_none());
            assert_eq!(game.packets[tick as usize], play::PlayerAction {
                action: 0, pos: [tick, 64, 0], direction: 1, sequence: tick + 1,
            });
        }
        assert_eq!(game.packets.len(), 8, "instant breaks only send START");
        assert!(game.cracks.borrow().is_empty(), "an instant break tells no crack");
    }
    // Gradual breaking still sends STOP and waits five continuation ticks.
    let mut game = Game::new(1.0, 15.0, false);
    game.remote_mining(true);
    assert!(game.world.broken.is_empty());
    // The dig plays the hit sound once, when it starts (#2277): the server's
    // destroy progress level events play it while the block is mined.
    assert_eq!(game.audio.played, ["hit"]);
    game.remote_mining(false);
    assert!(game.world.broken.is_empty());
    game.remote_mining(false);
    assert_eq!(game.world.broken.len(), 1);
    assert_eq!(game.audio.played, ["hit"], "the client must not play the mining sound in the loop");
    // Half the block a tick: -1 at the start, stage 5 on the next tick, and -1 once the
    // finished break resets the progress.
    assert_eq!(game.told(), [-1, 5, -1]);
    assert_eq!(game.packets.iter().map(|p| p.action).collect::<Vec<_>>(), [0, 3]);
    assert_eq!(game.remote.as_ref().unwrap().destroy_delay, 5);
    game.hit.pos[0] = 1;
    for _ in 0..5 {
        game.remote_mining(false);
        assert_eq!(game.packets.len(), 2);
    }
    game.remote_mining(false);
    assert_eq!(game.packets.len(), 3);
    assert_eq!(game.packets[2].action, 0);
    // Creative also keeps its five-tick delay, even for zero-hardness blocks.
    let mut game = Game::new(0.0, 1.0, true);
    game.remote_mining(true);
    game.hit.pos[0] = 1;
    assert_eq!(game.remote.as_ref().unwrap().destroy_delay, 5);
    for _ in 0..5 {
        game.remote_mining(false);
        assert_eq!(game.world.broken.len(), 1);
    }
    game.remote_mining(false);
    assert_eq!(game.world.broken.len(), 2);
    assert_eq!(game.remote.as_ref().unwrap().destroy_delay, 5);
    // A restricted tool must neither predict a break nor send START in Creative.
    let mut game = Game::new(1.0, 1.0, true);
    game.res.tool_allows_creative = false;
    game.remote_mining(true);
    game.remote_mining(false);
    assert!(game.world.broken.is_empty());
    assert!(game.packets.is_empty());
    // Survival still mines with the same tool. Switching to Creative aborts the crack.
    game.creative = false;
    game.remote_mining(true);
    assert_eq!(game.packets[0].action, 0);
    game.creative = true;
    game.remote_mining(false);
    assert_eq!(game.packets.iter().map(|p| p.action).collect::<Vec<_>>(), [0, 2]);
    // stopDestroyBlock keeps destroyBlockPos and the item and zeroes only the progress, so a
    // resumed dig on the same block sends no new START (#4124).
    let stopped = game.remote.as_ref().unwrap();
    assert_eq!(
        stopped.destroying.map(|(p, _, progress)| (p, progress)),
        Some((game.hit.pos, 0.0))
    );
    assert!(!stopped.is_destroying);
    assert!(game.mining.is_none());
    assert!(game.world.broken.is_empty());
    // An adventure player without can_break (#3027): startDestroyBlock
    // refuses before predicting, so nothing breaks, cracks or is sent.
    for (hardness, speed) in [(0.0, 1.0), (1.0, 15.0)] {
        let mut game = Game::new(hardness, speed, false);
        game.restricted = true;
        game.remote_mining(true);
        for _ in 0..40 {
            game.remote_mining(false);
        }
        assert!(game.world.broken.is_empty());
        assert!(game.packets.is_empty());
        assert!(game.audio.played.is_empty());
        assert!(game.mining.is_none());
        assert!(game.remote.as_ref().unwrap().destroying.is_none());
    }
    // A gradual break at A, then an instant break at B, then another at C: the instant
    // break leaves A as the running target, so each later start aborts A again.
    let mut game = Game::new(1.0, 1.0, false);
    game.hit.pos = [1, 64, 0];
    game.remote_mining(true);
    game.res.speed = 60.0;
    game.hit.pos = [2, 64, 0];
    game.remote_mining(true);
    assert_eq!(game.remote.as_ref().unwrap().destroying.map(|(p, _, _)| p), Some([1, 64, 0]));
    assert!(game.remote.as_ref().unwrap().is_destroying);
    game.hit.pos = [3, 64, 0];
    game.remote_mining(true);
    assert_eq!(
        game.packets.iter().map(|p| (p.action, p.pos)).collect::<Vec<_>>(),
        [
            (0, [1, 64, 0]),
            (2, [1, 64, 0]),
            (0, [2, 64, 0]),
            (2, [1, 64, 0]),
            (0, [3, 64, 0]),
        ]
    );
    assert_eq!(game.world.broken, [[2, 64, 0], [3, 64, 0]]);
}
'''.replace("SCORING", scoring).replace("METHOD", source)
        with tempfile.TemporaryDirectory(prefix="remote-mining-") as directory:
            path = Path(directory)
            (path / "main.rs").write_text(fixture)
            probe = path / ("probe.exe" if os.name == "nt" else "probe")
            compile_result = subprocess.run(
                ["rustc", "--edition=2024", str(path / "main.rs"), "-o", str(probe)],
                capture_output=True, text=True,
            )
            self.assertEqual(compile_result.returncode, 0, compile_result.stderr)
            result = subprocess.run([str(probe)], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
