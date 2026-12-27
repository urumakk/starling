//! Breaking blocks: a held tool mining a block, `break_block` and the player's break with its drops
//! (`Block.popResource` for a broken block), the destroy-progress cracks shown to everyone, and a
//! bundle dropping its content.
use super::*;

fn vein_ore(name: &str) -> bool {
    let Some(block) = name.strip_prefix("minecraft:") else {
        return false;
    };
    matches!(block, "nether_quartz_ore" | "nether_gold_ore")
        || matches!(
            block.strip_prefix("deepslate_").unwrap_or(block),
            "coal_ore"
                | "iron_ore"
                | "copper_ore"
                | "gold_ore"
                | "redstone_ore"
                | "lapis_ore"
                | "diamond_ore"
                | "emerald_ore"
        )
}

/// Expand only through successful breaks. The origin was already mined.
fn visit_vein<E>(
    origin: [i32; 3],
    mut mine: impl FnMut([i32; 3]) -> std::result::Result<bool, E>,
) -> std::result::Result<(), E> {
    let mut queue = vec![origin];
    let mut seen = std::collections::BTreeSet::from([origin]);
    let mut head = 0;
    while head < queue.len() {
        let pos = queue[head];
        head += 1;
        for axis in 0..3 {
            for step in [-1, 1] {
                let mut next = pos;
                let Some(value) = pos[axis].checked_add(step) else {
                    continue;
                };
                next[axis] = value;
                if seen.insert(next) && mine(next)? {
                    queue.push(next);
                    if queue.len() == 16 {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

impl Game<'_> {
    /// `ItemStack.mineBlock` for the held stack once a survival player has
    /// mined the block `name`: an item with a `tool` component counts as used
    /// and loses its `damage_per_block` on a block that doesn't break
    /// instantly (`ShearsItem`: on any block but fire).
    pub(super) fn mine_block_with_held(&mut self, name: &str, hardness: f32) -> Option<ItemStack> {
        let stack = self.inventory[self.selected].clone()?;
        let per_block = self.items().mining_damage(&stack)?;
        let max = self.items().mining_damage_capacity(&stack);
        let wears = if self.stack_shears(&stack, super::item_abilities::ability::SHEARS_DIG) {
            !self.items().block_in_tag("minecraft:fire", name)
        } else {
            hardness != 0.0
        };
        let broken = if wears && per_block > 0 && max > 0 {
            self.with_hand(Hand::Main, |game| {
                game.apply_held_damage(
                    per_block,
                    sunrise_core::equipment_slot::EquipmentSlot::MainHand,
                )
            })
        } else {
            None
        };
        self.award_stat("used", &stack.item, 1);
        broken
    }

    pub(super) fn break_block(&mut self, pos: [i32; 3]) -> Result<()> {
        if self.remote.is_some()
            || self.lan.is_some()
            || self.lan_acting.is_some()
            || self.creative
            || self.mode_id() != 0
            || !self.active_player_breaks.is_empty()
            || !self.held_mapping(Mapping::Sneak)
            || self.res.items().get("vein_miner_bridge:enabled").is_none()
            || self.world.carrier_fences.locks_cell(&pos)
        {
            return self.carrier_break_block(pos);
        }
        let [x, y, z] = pos;
        let state = self.world.block(x, y, z);
        let ore = self.res.facts().get(state).name.clone();
        let slot = self.selected;
        let Some(tool) = self.inventory[slot].as_ref() else {
            return self.carrier_break_block(pos);
        };
        if !vein_ore(&ore)
            || !tool.item.ends_with("_pickaxe")
            || !self.res.items().correct_for_drops(Some(tool), &ore)
        {
            return self.carrier_break_block(pos);
        }
        let pick = tool.item.clone();
        let dim = self.dim;
        if !self.player_break_block(pos, None)? {
            return Ok(());
        }
        visit_vein(pos, |next| {
            let [x, y, z] = next;
            if self.dim != dim
                || self.selected != slot
                || self.mode_id() != 0
                || self.creative
                || !self.world.is_loaded_at(x, y, z)
                || self.world.carrier_fences.locks_cell(&next)
            {
                return Ok(false);
            }
            let Some(tool) = self.inventory[slot].as_ref() else {
                return Ok(false);
            };
            if tool.item != pick
                || !self.res.items().correct_for_drops(Some(tool), &ore)
                || self.res.facts().get(self.world.block(x, y, z)).name != ore
            {
                return Ok(false);
            }
            // Keep player checks, loot, experience, enchantments and tool wear.
            self.player_break_block(next, None)
        })
    }

    /// `ServerPlayerGameMode.destroyBlock`: whether the block was removed. Collects this
    /// break's item drops instead of spawning them if a destination was supplied.
    pub(super) fn player_break_block(
        &mut self,
        pos: [i32; 3],
        collect: Option<&mut Vec<ItemStack>>,
    ) -> Result<bool> {
        self.with_player_actor(|game| game.break_block_as_player(pos, collect))
    }

    /// `BundleItem.dropContent`: `removeOneItemFromBundle` and `Player.drop`,
    /// then the drop sound and the used statistic.
    pub(super) fn drop_bundle_content(&mut self, slot: usize) {
        let items = self.items();
        let Some(mut bundle) = self.stack_in(slot).cloned() else {
            return;
        };
        let Some(mut contents) = sunrise_client::bundle::Contents::of(items, &bundle) else {
            return;
        };
        let Some(removed) = contents.remove_one(items) else {
            return;
        };
        contents.store(items, &mut bundle);
        let item = Arc::clone(&bundle.item);
        *self.stack_in_mut(slot) = Some(bundle);
        let Some(position) = self.player.as_ref().map(|p| p.position) else {
            return;
        };
        let at = [position.x, position.y, position.z];
        // playRemoveOneSound, then Player.drop and playDropContentsSound at
        // the player's block.
        let pitch = 0.8 + self.world.random.next_float() * 0.4;
        self.play_audio(sunrise_client::bundle::REMOVE_ONE, Some(at), 0.8, pitch);
        self.player_drop(removed);
        let block = BlockPos::containing(position);
        let pitch = 0.8 + self.world.random.next_float() * 0.4;
        self.play_audio(
            sunrise_client::bundle::DROP_CONTENTS,
            Some([block.x, block.y, block.z].map(|v| f64::from(v) + 0.5)),
            0.8,
            pitch,
        );
        self.award_stat("used", &item, 1);
    }

    /// `ServerPlayerGameMode.tick` while a player digs: level event 2020 every
    /// fourth tick since the START (the hit sound), else 2019 (the crack only),
    /// for everyone around, the digger included (`levelEvent(null, ...)`).
    pub(super) fn destroy_progress_event(&mut self, pos: [i32; 3], face: [i32; 3], ticks: u32) {
        let id = if ticks.is_multiple_of(4) { 2020 } else { 2019 };
        let direction = sunrise_core::geometry::Direction::ALL
            .iter()
            .position(|d| d.normal() == face)
            .unwrap_or(1);
        self.level_event_at(id, pos, direction as i32);
    }

    /// `LevelRenderer.destroyBlockProgress`: any stage outside 0..10 clears the breaker.
    pub(crate) fn destroy_block_progress(&mut self, breaker: i32, pos: [i32; 3], progress: i32) {
        self.expire_client_cracks();
        if (0..10).contains(&progress) {
            let stage = progress as u8;
            if let Some(crack) = self.destroying.get_mut(&breaker)
                && crack.pos == pos
                && crack.stage == stage
            {
                crack.updated_at = self.world.game_time;
                return;
            }
            // Publish the stage before dispatch: a same-stage client setter
            // from this block's part must refresh it, not enter the hook again.
            self.destroying.insert(
                breaker,
                crate::game::client_cracks::ClientCrack {
                    pos,
                    stage,
                    updated_at: self.world.game_time,
                    positions: Vec::new(),
                },
            );
            self.with_break_progress_positions(pos, stage, |game, positions| {
                if let Some(crack) = game.destroying.get_mut(&breaker)
                    && crack.pos == pos
                    && crack.stage == stage
                {
                    crack.positions = positions;
                }
            });
        } else {
            self.destroying.remove(&breaker);
        }
    }
}

#[cfg(test)]
mod vein_tests {
    use super::*;

    #[test]
    fn only_vanilla_ores() {
        for ore in ["iron_ore", "deepslate_diamond_ore", "nether_quartz_ore"] {
            assert!(vein_ore(&format!("minecraft:{ore}")));
        }
        for other in ["minecraft:stone", "minecraft:gold_block", "other:iron_ore"] {
            assert!(!vein_ore(other));
        }
    }

    #[test]
    fn no_diagonals_revisits_or_crossing_refused_cells() {
        let mut attempts = std::collections::BTreeSet::new();
        visit_vein([0; 3], |pos| {
            assert!(attempts.insert(pos));
            Ok::<_, ()>(pos == [0, 1, 0])
        })
        .unwrap();
        assert!(attempts.contains(&[0, 2, 0]));
        assert!(!attempts.contains(&[0; 3]));
        assert!(!attempts.contains(&[1, 0, 1]));
        assert!(!attempts.contains(&[2, 0, 0]));
    }

    #[test]
    fn cap_includes_origin_and_errors_stop_expansion() {
        let mut count = 1;
        visit_vein([i32::MAX; 3], |_| {
            count += 1;
            Ok::<_, ()>(true)
        })
        .unwrap();
        assert_eq!(count, 16);
        assert_eq!(visit_vein([0; 3], |_| Err("stop")), Err("stop"));
    }
}
