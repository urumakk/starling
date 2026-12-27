//! A click that uses the held item at nothing or at an entity (`Minecraft.startUseItem`,
//! `Player.interactOn`), the context a block's use sees, and the mod hooks that cancel a placement
//! or an emptied bucket.
use super::*;

/// A successful main-hand use exhausted the selected stack. Move a whole stack,
/// never merge counts or take from another hotbar slot, equipment or the cursor.
fn refill_after_use(inventory: &mut [Option<ItemStack>], slot: usize, before: &ItemStack) {
    if slot >= 9 || before.count != 1 || !matches!(inventory.get(slot), Some(None)) {
        return;
    }
    let source = (9..inventory.len().min(36)).find(|&index| {
        inventory[index]
            .as_ref()
            .is_some_and(|s| s.count > 0 && s.same_item_same_components(before))
    });
    if let Some(source) = source {
        inventory.swap(slot, source);
    }
}

/// Singleplayer packets run as a guest turn on the integrated server. Only
/// the owner's real turn may use presets while the world is private.
fn private_owner(owner: Option<u128>, actor: Option<u128>, published: bool, fake: bool) -> bool {
    !published && !fake && owner.is_some() && owner == actor
}

impl Game<'_> {
    pub(super) fn local_survival_turn(&self) -> bool {
        self.remote.is_none()
            && !self.creative
            && self.mode_id() == 0
            && self.lan_acting.is_some()
            && private_owner(
                self.serving.as_ref().map(|server| server.owner),
                self.lan_acting_uuid,
                self.published_port().is_some(),
                self.lan_acting_fake,
            )
    }

    /// The hand whose use ended the click, if any.
    pub(super) fn use_item(&mut self) -> Result<Option<Hand>> {
        self.with_player_actor(|game| game.use_item_as_player())
    }

    /// `Minecraft.startUseItem`: the main hand, then the off hand.
    pub(super) fn use_item_as_player(&mut self) -> Result<Option<Hand>> {
        // Spectators only look (MultiPlayerGameMode.useItemOn/useItem pass),
        // but on a server a spectator's use on a block opens the block's
        // menu (ServerPlayerGameMode.useItemOn).
        if self.spectator() {
            if let Some(GuestUse::OnBlock { hand, .. }) = self.guest_use
                && let Some(hit) = self.pick()
            {
                self.with_hand(hand, |game| {
                    let held = game.held().cloned();
                    if matches!(
                        game.right_click_block(&hit, hand, held.as_ref()),
                        native_hooks::BlockClickAnswer::Go { .. }
                    ) {
                        game.spectator_open_menu(hit.pos);
                    }
                });
            }
            return Ok(None);
        }
        // A carrot or warped fungus on a stick boosts the ridden pig or strider.
        // A guest's use packets name one hand and touch no entity: the client
        // sends one per hand and part of its click, and Interact for entities.
        let guest = self.guest_use;
        if let Some(GuestUse::Entity(hand, target)) = guest {
            return Ok(self
                .with_hand(hand, |g| g.interact_entity(Some(target)))?
                .then_some(hand));
        }
        let on_block = matches!(guest, Some(GuestUse::OnBlock { .. }));
        if !on_block
            && self.riding.is_some()
            && let Some(item) = self.held().map(|s| s.item.clone())
            && self.use_steering_stick(&item)
        {
            return Ok(Some(Hand::Main));
        }
        if guest.is_none() && self.interact_entity(None)? {
            return Ok(Some(Hand::Main));
        }
        // An EntityHitResult may fall through to Item.use, never to useItemOn.
        let block_hit = match guest {
            Some(GuestUse::OnBlock { .. }) => self.pick(),
            Some(GuestUse::Item(_)) => None,
            _ if self.entity_targeted() => None,
            _ => self.pick(),
        };
        let hands = match guest {
            Some(
                GuestUse::OnBlock { hand, .. } | GuestUse::Item(hand) | GuestUse::Entity(hand, _),
            ) => {
                vec![hand]
            }
            None => Hand::BOTH.to_vec(),
        };
        let entity = guest.is_none() && self.entity_targeted();
        for hand in hands {
            // The off hand's turn starts on the entity too (Minecraft.startUseItem).
            if entity && hand == Hand::Off && self.with_hand(hand, |g| g.interact_entity(None))? {
                return Ok(Some(hand));
            }
            let slot = self.selected;
            let refill = if hand == Hand::Main && self.local_survival_turn() {
                self.inventory[slot]
                    .as_ref()
                    .filter(|stack| {
                        stack.count == 1
                            && self.res.items().get("hotbar_fill_bridge:enabled").is_some()
                    })
                    .cloned()
            } else {
                None
            };
            if self.with_hand(hand, |game| game.use_hand(block_hit.as_ref()))? {
                if let Some(before) = refill
                    && slot == self.selected
                    && !self.use_failed
                    && self.screen == Screen::Playing
                {
                    refill_after_use(&mut self.inventory, slot, &before);
                }
                return Ok(Some(hand));
            }
        }
        Ok(None)
    }

    /// The index in `list` of the entity an interact packet's `target` names,
    /// by its server id (`Level.getEntity(id)`), or None for an id this level
    /// does not hold: `handleInteract` finds nothing then either.
    pub(super) fn named_entity<T>(
        list: &[T],
        target: i32,
        id: impl Fn(&T) -> u32,
    ) -> Option<usize> {
        list.iter().position(|e| id(e) as i32 == target)
    }

    /// Whether `now` is still the stack `before` was: the same item and the
    /// same count, or both empty. The check after a hook that may change the
    /// world is this shallow on purpose; components are not compared.
    pub(super) fn same_item_and_count(now: Option<&ItemStack>, before: Option<&ItemStack>) -> bool {
        match (now, before) {
            (None, None) => true,
            (Some(a), Some(b)) => a.item == b.item && a.count == b.count,
            _ => false,
        }
    }

    /// `Player.interactOn` with the acting hand: whether it took the click. A
    /// guest's interact packet names its entity (`target`), which the helpers
    /// use as it is; the local player picks from the crosshair instead, the
    /// way `Minecraft.hitResult` does. `native_entity_interact_specific` and
    /// `native_interact_entity` hear it first; a claim swings the hand and
    /// ends the click.
    pub(super) fn interact_entity(&mut self, target: Option<InteractTarget>) -> Result<bool> {
        // Native mods, where Player.interactOn starts: before the entity's
        // own interact and the item's interactLivingEntity. The entity is the
        // one the packet named, or the one the crosshair picked.
        let (named, distance) = match target {
            Some(t) => (Some(t.id), None),
            None => match self.crosshair_entity_hit() {
                Some(hit) => (Some(hit.id), Some(hit.distance)),
                None => (None, None),
            },
        };
        // The mod hooks hear no natural fence knot (#13036): its click
        // keeps the knot's own path below.
        if let Some(id) = named
            && let Some(entity) = self
                .level_entity(id)
                .filter(|t| !matches!(t, commands::Target::Knot(_)))
        {
            // The point clicked, measured from the entity's position: a
            // guest's packet carries it, and the local player's is where the
            // crosshair's ray met the entity (`EntityHitResult.getLocation()`).
            let location = match target {
                Some(t) => Some(t.location),
                None => distance
                    .zip(self.aim())
                    .zip(self.target_position(entity))
                    .map(|((d, (eye, dir)), at)| {
                        std::array::from_fn(|k| eye[k] + dir[k] * d - at[k])
                    }),
            };
            let kind = self.target_type(entity);
            let stack = self.held().cloned();
            let mut claimed = false;
            if let Some(location) = location {
                self.native_entity_interact_specific(
                    id,
                    &kind,
                    stack.as_ref(),
                    location,
                    &mut claimed,
                );
            }
            if claimed {
                self.swing_arm();
                return Ok(true);
            }
            let mut result = None;
            self.native_entity_interact(self.hand, id, &kind, stack.as_ref(), &mut result);
            if let Some(answer) = result
                && !matches!(
                    answer,
                    mod_api::InteractionResult::Pass | mod_api::InteractionResult::TryWithEmptyHand
                )
            {
                return Ok(self.interaction_consumed(answer));
            }
            if matches!(entity, commands::Target::General(_)) {
                // A plain Entity has no default interaction. A pass stays on this row.
                return Ok(false);
            }
        }
        // `AbstractNautilus.interact` keeps a clicked nautilus
        // (`setPersistenceRequired`), used or not, before its own handling runs.
        self.nautilus_clicked(named);
        Ok(self.interact_frame(target)
            || self.interact_armor_stand(target)
            || self.interact_cushion(target)
            || self.interact_boat(target)
            || self.interact_cart(target)
            || self.interact_mob(target)?
            || self.item_interact_mob(target))
    }

    /// Asks the mods whether the acting guest may empty `stack` at `pos`
    /// (`native_bucket_empty`): true when one cancelled it. A game's own
    /// player is not asked.
    pub(super) fn bucket_empty_cancelled(&mut self, stack: &ItemStack, pos: [i32; 3]) -> bool {
        let (Some(uuid), Some(name)) = (self.lan_acting_uuid, self.lan_acting_name.clone()) else {
            return false;
        };
        let mod_fluid = sunrise_world::fluid::mod_fluid_of_bucket(&stack.item);
        let fluid = match &*stack.item {
            "minecraft:lava_bucket" => "minecraft:lava",
            "minecraft:powder_snow_bucket" => "minecraft:powder_snow",
            _ => mod_fluid.map_or("minecraft:water", |fluid| fluid.get().id.as_str()),
        };
        let mut cancel = false;
        self.native_bucket_empty(uuid, &name, pos, fluid, &mut cancel);
        cancel
    }

    /// The player as a block's `useItemOn` / `useWithoutItem` sees them.
    pub(super) fn use_context(&self) -> PlayerContext {
        PlayerContext {
            yaw: self.yaw,
            pitch: self.pitch,
            may_build: self.may_build(),
            can_eat: self.creative
                || self
                    .player
                    .as_ref()
                    .is_some_and(|p| p.health.food.food < 20),
            game_master: self.can_use_game_master_blocks(),
            // RespawnConfig.isSamePosition compares the dimension and the block;
            // where an anchor cannot set spawn (`canSetSpawn`), a click on it
            // explodes before that comparison.
            respawn_point: self
                .respawn_config
                .filter(|c| self.anchor_works() && c.dim == self.dim)
                .map(|c| BlockPos::new(c.pos[0], c.pos[1], c.pos[2])),
        }
    }
}

#[cfg(test)]
mod refill_tests {
    use super::*;

    #[test]
    fn only_the_private_integrated_owner_can_apply_presets() {
        assert!(private_owner(Some(7), Some(7), false, false));
        assert!(!private_owner(Some(7), Some(8), false, false));
        assert!(!private_owner(Some(7), Some(7), true, false));
        assert!(!private_owner(Some(7), Some(7), false, true));
        assert!(!private_owner(None, Some(7), false, false));
        assert!(!private_owner(None, None, false, false));
        assert!(!private_owner(Some(7), None, false, false));
    }

    #[test]
    fn refill_moves_one_whole_matching_stack() {
        let mut slots = vec![None; 41];
        let before = ItemStack::new("minecraft:stone", 1);
        let mut different = before.clone();
        different.damage = 1;
        slots[2] = Some(before.clone());
        slots[9] = Some(different);
        slots[10] = Some(ItemStack::new("minecraft:dirt", 12));
        slots[35] = Some(ItemStack::new("minecraft:stone", 1024));
        let mut expected = slots.clone();
        expected.swap(35, 1);
        refill_after_use(&mut slots, 1, &before);
        assert_eq!(slots, expected);
        refill_after_use(&mut slots, 1, &before);
        assert_eq!(slots, expected);
    }

    #[test]
    fn refill_never_substitutes_another_potion() {
        let mut slots = vec![None; 36];
        let wanted = ItemStack::new("minecraft:potion", 1).with_potion("minecraft:healing");
        let other = ItemStack::new("minecraft:potion", 1).with_potion("minecraft:poison");
        slots[9] = Some(other.clone());
        slots[10] = Some(wanted.clone());
        refill_after_use(&mut slots, 0, &wanted);
        assert_eq!(slots[0], Some(wanted));
        assert_eq!(slots[9], Some(other));
        assert!(slots[10].is_none());
    }

    #[test]
    fn refill_respects_remainders_and_protected_slots() {
        let before = ItemStack::new("minecraft:stone", 1);
        let mut slots = vec![None; 41];
        for index in [0, 8, 36, 40] {
            slots[index] = Some(before.clone());
        }
        let expected = slots.clone();
        refill_after_use(&mut slots, 1, &before);
        assert_eq!(slots, expected);
        slots[1] = Some(ItemStack::new("minecraft:bucket", 1));
        slots[9] = Some(before.clone());
        let expected = slots.clone();
        refill_after_use(&mut slots, 1, &before);
        refill_after_use(&mut slots, 10, &before);
        assert_eq!(slots, expected);
    }
}
