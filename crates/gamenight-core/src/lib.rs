//! GameNight core: the party is persistent, games are disposable sessions.
//!
//! This crate is deliberately IO-free. [`GameNight::handle`] takes a
//! [`Command`], mutates the night, and returns [`Effect`]s for the daemon to
//! execute. Every rule of the evening — seat assignment, warm sessions,
//! instant transitions, avatar voting — lives here and is tested here.

pub mod activity;
mod night;
mod playlist;
mod session;
mod vote;

pub use night::{
    Command, Effect, GameCommand, GameNight, PartyCarry, PlayerDataStore, PlayerSettingsStore,
    SavedPlayerData, ROOM_CLOSES_AFTER,
};
pub use playlist::Playlist;
pub use session::{IllegalTransition, Session};
pub use vote::VoteBoard;

#[cfg(test)]
mod night_tests {
    use super::*;
    use gamenight_protocol::{
        GameId, GameMeta, PlayerId, PlaylistEntry, SeatOccupant, SessionId, SessionPhase,
        VoteOption,
    };

    fn join_cmd(name: &str, seat: Option<u8>, color: Option<&str>) -> Command {
        Command::JoinParty {
            name: name.into(),
            seat,
            color: color.map(|s| s.into()),
            avatar: None,
            library: Vec::new(),
        }
    }

    #[test]
    fn two_reds_never_share_a_room_and_the_first_keeps_it() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Ann", None, Some("#ff5555")));
        night.handle(join_cmd("Bob", None, Some("#e53935")));
        let players = night.snapshot().players;
        assert_eq!(players[0].color.as_deref(), Some("#ff5555"));
        let bob = players[1].color.clone().unwrap();
        assert!(!crate::night::similar_colors(&bob, "#ff5555"), "{bob}");
        // The palettes stay usable: none of their colours look alike.
        let clothing = [
            "#ff5555", "#ff8f3f", "#ffc94a", "#7ddf64", "#3fd0c9", "#55a0ff", "#8b7bff", "#c792ea",
            "#ff7ab8", "#b0764a", "#9aa5b1", "#4a5568",
        ];
        for list in [&clothing[..], &gamenight_protocol::guest_face::COLORS[..]] {
            for (i, a) in list.iter().enumerate() {
                for b in &list[i + 1..] {
                    assert!(!crate::night::similar_colors(a, b), "{a} ~ {b}");
                }
            }
        }
        assert!(crate::night::similar_colors("#ff5555", "#e36c76"));
        assert!(!crate::night::similar_colors("#ff8f3f", "#b0764a"));
    }

    #[test]
    fn guests_receive_stable_shared_artwork_and_distinct_colors() {
        let mut night = GameNight::new(4);
        for name in ["A", "B", "C", "D"] {
            night.handle(join_cmd(name, None, None));
        }
        let before = night.snapshot();
        let colors: std::collections::HashSet<_> =
            before.players.iter().map(|p| p.color.clone()).collect();
        assert_eq!(colors.len(), 4);
        for player in &before.players {
            let art = gamenight_protocol::Avatar::parse(player.avatar.as_deref().unwrap()).unwrap();
            assert_eq!((art.width, art.height), (48, 48));
            assert!(!art.is_blank());
            assert!(player.skin_color.is_some());
        }
        night.handle(Command::LeaveParty {
            player_id: before.players[3].id,
        });
        for (before, after) in before.players.iter().zip(night.snapshot().players.iter()) {
            assert_eq!(before.avatar, after.avatar);
            assert_eq!(before.skin_color, after.skin_color);
            assert_eq!(before.color, after.color);
        }
    }

    #[test]
    fn joining_with_saved_artwork_does_not_replace_it_with_guest_art() {
        let mut night = GameNight::new(2);
        for artwork in ["", "saved profile artwork"] {
            night.handle(Command::JoinParty {
                name: "Saved player".into(),
                seat: None,
                color: Some("#123456".into()),
                avatar: Some(artwork.into()),
                library: vec![],
            });
        }
        let snapshot = night.snapshot();
        assert_eq!(snapshot.players[0].avatar.as_deref(), Some(""));
        assert_eq!(
            snapshot.players[1].avatar.as_deref(),
            Some("saved profile artwork")
        );
        assert_eq!(snapshot.players[0].color.as_deref(), Some("#123456"));
        assert_ne!(snapshot.players[1].color, snapshot.players[0].color);
        assert!(snapshot.players.iter().all(|p| p.skin_color.is_none()));
    }

    fn entry(id: &str) -> PlaylistEntry {
        PlaylistEntry {
            game: GameId::new(id),
            title: id.to_uppercase(),
        }
    }

    fn meta(id: &str) -> GameMeta {
        GameMeta {
            id: GameId::new(id),
            title: id.to_uppercase(),
            beta: false,
            version: None,
            tagline: None,
            cover: None,
            icon: None,
            screenshot: None,
            live_screenshot: None,
            color: None,
            emoji: None,
            players: None,
            min_players: None,
            max_players: None,
            best_players: None,
            play_with: Default::default(),
            min_phones: None,
            launch: None,
        }
    }

    /// Pull the session id out of the single `Prepare` effect, if present.
    fn prepared_session(fx: &[Effect]) -> Option<(GameId, SessionId)> {
        fx.iter().find_map(|e| match e {
            Effect::ToGame {
                game,
                session,
                command: GameCommand::Prepare { .. },
            } => Some((game.clone(), *session)),
            _ => None,
        })
    }

    fn started_session(fx: &[Effect]) -> Option<SessionId> {
        fx.iter().find_map(|e| match e {
            Effect::ToGame {
                session,
                command: GameCommand::Start,
                ..
            } => Some(*session),
            _ => None,
        })
    }

    fn disposed_sessions(fx: &[Effect]) -> Vec<SessionId> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::ToGame {
                    session,
                    command: GameCommand::Dispose,
                    ..
                } => Some(*session),
                _ => None,
            })
            .collect()
    }

    fn activity(controller: &str) -> Command {
        Command::ControllerInput {
            game: None,
            session: None,
            controller: controller.into(),
        }
    }
    fn press_a(controller: &str) -> Command {
        Command::ControllerJoin {
            controller: controller.into(),
        }
    }
    fn idle(seconds: u64) -> Command {
        Command::PresenceTick {
            elapsed: std::time::Duration::from_secs(seconds),
        }
    }

    #[test]
    fn queue_append_and_front_preserve_playing_game_and_order() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("a"), meta("b"), meta("c")]);
        for id in ["a", "b", "c"] {
            night.handle(Command::GameConnected {
                game: GameId::new(id),
            });
        }
        night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b")],
        });
        night.handle(Command::QueueGame {
            game: GameId::new("c"),
            first: false,
        });
        assert_eq!(
            night
                .snapshot()
                .playlist
                .entries
                .iter()
                .map(|e| e.game.0.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"],
            "queued after the picks so far, in order"
        );
        night.handle(Command::QueueGame {
            game: GameId::new("b"),
            first: true,
        });
        assert_eq!(
            night
                .snapshot()
                .playlist
                .entries
                .iter()
                .map(|e| e.game.0.as_str())
                .collect::<Vec<_>>(),
            ["b", "a", "c"],
            "first moves it to the top instead of repeating it"
        );
        let warm = night.snapshot().warm_session.unwrap();
        night.handle(Command::SessionReady { session: warm.id });
        assert!(
            night.snapshot().active_session.is_none(),
            "queue edits never launch an idle game"
        );
        night.handle(Command::Next);
        let active = night.snapshot().active_session.unwrap();
        night.handle(Command::QueueGame {
            game: GameId::new("c"),
            first: true,
        });
        let after = night.snapshot();
        assert_eq!(after.active_session.unwrap().id, active.id);
        assert_eq!(
            after
                .playlist
                .entries
                .iter()
                .map(|e| e.game.0.as_str())
                .collect::<Vec<_>>(),
            ["b", "c", "a", "b"]
        );
        assert_eq!(after.playlist.queued, 2);
        assert_eq!(after.warm_session.unwrap().game, GameId::new("c"));
    }

    #[test]
    fn queue_next_stays_in_lobby_when_replacement_becomes_ready() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        for id in ["a", "b"] {
            night.handle(Command::GameConnected {
                game: GameId::new(id),
            });
        }
        night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b")],
        });
        night.handle(Command::QueueNext {
            game: GameId::new("b"),
        });
        let warm = night.snapshot().warm_session.unwrap();
        assert_eq!(warm.game, GameId::new("b"));
        night.handle(Command::SessionReady { session: warm.id });
        assert!(night.snapshot().active_session.is_none());
        assert_eq!(
            night.snapshot().warm_session.unwrap().phase,
            SessionPhase::Ready
        );
    }

    #[test]
    fn inactivity_warns_then_sleeps_and_input_wakes_the_same_identity() {
        use gamenight_protocol::PresenceState::*;
        let mut night = GameNight::default();
        night.handle(join_cmd("Joep", None, None));
        let player = night.snapshot().players[0].clone();
        night.handle(Command::BindController {
            player_id: player.id,
            controller: "ordinal:2".into(),
        });
        night.handle(idle(59));
        assert_eq!(night.snapshot().presence[0].state, Active);
        night.handle(idle(1));
        assert_eq!(night.snapshot().presence[0].state, Warning);
        night.handle(idle(15));
        assert_eq!(night.snapshot().presence[0].state, Sleeping);
        night.handle(activity("ordinal:2"));
        assert_eq!(night.snapshot().presence[0].state, Active);
        assert_eq!(night.snapshot().players, vec![player]);
        night.handle(idle(59));
        assert_eq!(night.snapshot().presence[0].state, Active);
    }

    #[test]
    fn instant_join_is_opt_in_idempotent_and_session_scoped() {
        let mut night = GameNight::default();
        let mut game = meta("arena");
        game.max_players = Some(2);
        night.set_library(vec![game]);
        night.handle(join_cmd("First", None, None));
        let first = night.snapshot().players[0].id;
        night.handle(Command::BindController {
            player_id: first,
            controller: "ordinal:0".into(),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("arena"),
        });
        night.handle(Command::SetPlaylist {
            entries: vec![entry("arena")],
        });
        let session = night.snapshot().warm_session.unwrap().id;
        night.handle(Command::SessionReady { session });
        assert_eq!(night.snapshot().players.len(), 1);
        night.handle(idle(100)); // legacy game cannot report activity
        assert_eq!(
            night.snapshot().presence[0].state,
            gamenight_protocol::PresenceState::Active
        );
        night.handle(Command::Participation {
            game: GameId::new("arena"),
            session,
            instant_join: true,
        });
        night.handle(Command::ControllerInput {
            game: Some(GameId::new("impostor")),
            session: Some(session),
            controller: "ordinal:1".into(),
        });
        assert_eq!(night.snapshot().players.len(), 1);
        night.handle(activity("ordinal:1"));
        assert_eq!(
            night.snapshot().players.len(),
            1,
            "a touch only shows the hint"
        );
        let fx = night.handle(press_a("ordinal:1"));
        assert_eq!(night.snapshot().players.len(), 2);
        assert_eq!(night.snapshot().active_session.unwrap().id, session);
        assert!(fx.iter().any(|e| matches!(e, Effect::ToGame { command: GameCommand::PartyUpdated { seats, .. }, .. } if seats.iter().filter(|s| s.occupant.player_id().is_some()).count() == 2)));
        night.handle(press_a("ordinal:1"));
        night.handle(press_a("ordinal:2"));
        assert_eq!(
            night.snapshot().players.len(),
            2,
            "no duplicates, and the game is full"
        );
        night.handle(Command::OverlayOpened);
        night.handle(press_a("ordinal:3"));
        night.handle(Command::ControllerInput {
            game: Some(GameId::new("arena")),
            session: Some(session),
            controller: "ordinal:3".into(),
        });
        assert_eq!(night.snapshot().players.len(), 2);
    }

    #[test]
    fn a_paused_game_behind_the_lobby_still_allows_an_update() {
        let mut night = GameNight::default();
        night.handle(join_cmd("First", None, None));
        let first = night.snapshot().players[0].id;
        night.handle(Command::BindController {
            player_id: first,
            controller: "ordinal:0".into(),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("arena"),
        });
        night.handle(Command::SetPlaylist {
            entries: vec![entry("arena")],
        });
        let session = night.snapshot().warm_session.unwrap().id;
        night.handle(Command::SessionReady { session });
        night.handle(activity("ordinal:0"));
        assert!(night.snapshot().active_session.is_some());
        assert!(!night.between_games(), "never during play");
        night.handle(Command::OverlayOpened);
        assert!(night.between_games(), "back in the lobby");
        assert!(!night.couch_idle(), "someone just pressed a button");
        night.handle(idle(100));
        assert!(night.couch_idle());
    }

    #[test]
    fn games_without_instant_join_keep_their_roster_until_next_round() {
        let mut night = GameNight::default();
        night.handle(join_cmd("First", None, None));
        night.handle(Command::GameConnected {
            game: GameId::new("arena"),
        });
        night.handle(Command::SetPlaylist {
            entries: vec![entry("arena")],
        });
        let session = night.snapshot().warm_session.unwrap().id;
        night.handle(Command::Participation {
            game: GameId::new("arena"),
            session,
            instant_join: false,
        });
        night.handle(Command::SessionReady { session });
        let fx = night.handle(press_a("ordinal:1"));
        assert_eq!(night.snapshot().players.len(), 2);
        assert_eq!(night.snapshot().active_session.unwrap().id, session);
        assert!(fx.iter().any(
            |e| matches!(e, Effect::ToGame { command: GameCommand::PartyUpdated { seats, .. }, .. }
            if seats.iter().filter(|s| s.occupant.player_id().is_some()).count() == 1)
        ));
    }

    /// Return to the overlay during a two-player race. None skips participation.
    fn open_overlay_during_race(
        instant_join: Option<bool>,
    ) -> (GameNight, SessionId, PlayerId, PlayerId) {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        night.handle(Command::GameConnected {
            game: GameId::new("race"),
        });
        night.handle(Command::SetPlaylist {
            entries: vec![entry("race")],
        });
        let session = night.snapshot().warm_session.unwrap().id;
        if let Some(instant_join) = instant_join {
            night.handle(Command::Participation {
                game: GameId::new("race"),
                session,
                instant_join,
            });
        }
        night.handle(Command::SessionReady { session });
        let party = night.snapshot();
        assert_eq!(party.active_session.unwrap().id, session);
        let players = party.players;
        night.handle(Command::OverlayOpened);
        (night, session, players[0].id, players[1].id)
    }

    fn last_roster_player_ids(effects: &[Effect], session: SessionId) -> Option<Vec<PlayerId>> {
        effects.iter().rev().find_map(|effect| match effect {
            Effect::ToGame {
                session: updated_session,
                command: GameCommand::PartyUpdated { seats, .. },
                ..
            } if *updated_session == session => Some(
                seats
                    .iter()
                    .filter_map(|seat| seat.occupant.player_id())
                    .collect(),
            ),
            _ => None,
        })
    }

    #[test]
    fn kicking_a_player_mid_round_keeps_the_round_going() {
        // Joep, 10 December 2026: back to the lobby mid-race, kicked a
        // player, back to Space Racer: it loaded from scratch.
        for instant_join in [false, true] {
            let (mut night, session, a, b) = open_overlay_during_race(Some(instant_join));
            let fx = night.handle(Command::LeaveParty { player_id: b });
            assert_eq!(
                last_roster_player_ids(&fx, session),
                Some(vec![a]),
                "the game hears who is left"
            );
            let fx = night.handle(Command::OverlayClosed);
            assert!(disposed_sessions(&fx).is_empty(), "no new round: {fx:?}");
            assert!(resume_effect(&fx));
            assert_eq!(night.snapshot().active_session.unwrap().id, session);
        }
    }

    fn set_break(player_id: PlayerId, on: bool) -> Command {
        Command::SetBreak { player_id, on }
    }

    #[test]
    fn a_break_leaves_the_game_and_keeps_seat_profile_and_controller() {
        // Joep, 24 December 2026: sit down on the couch, the rest plays on.
        for instant_join in [true, false] {
            let (mut night, session, a, b) = open_overlay_during_race(Some(instant_join));
            night.handle(Command::BindController {
                player_id: b,
                controller: "ordinal:1".into(),
            });
            let before = night.snapshot();
            let fx = night.handle(set_break(b, true));
            assert_eq!(last_roster_player_ids(&fx, session), Some(vec![a]));
            let after = night.snapshot();
            assert_eq!(after.on_break, vec![b]);
            assert_eq!(
                (&after.players, &after.seats),
                (&before.players, &before.seats)
            );
            assert_eq!(night.seated_count(), 1);
            let fx = night.handle(Command::OverlayClosed);
            assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");

            // A in the running game steps back in, without a restart.
            let fx = night.handle(press_a("ordinal:1"));
            assert!(night.snapshot().on_break.is_empty());
            assert_eq!(night.snapshot().players.len(), 2);
            let expected = if instant_join { vec![a, b] } else { vec![a] };
            assert_eq!(last_roster_player_ids(&fx, session), Some(expected));
            assert!(disposed_sessions(&fx).is_empty());
            night.handle(Command::OverlayOpened);
            let fx = night.handle(Command::OverlayClosed);
            assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");
            assert_eq!(night.snapshot().active_session.unwrap().id, session);
        }
    }

    #[test]
    fn a_break_never_restarts_a_game_that_cannot_follow_it() {
        let (mut night, session, a, b) = open_overlay_during_race(None);
        night.handle(set_break(b, true));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");
        night.handle(Command::OverlayOpened);
        night.handle(set_break(b, false));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");
        // Someone really leaving still is a new round.
        night.handle(Command::OverlayOpened);
        night.handle(Command::LeaveParty { player_id: a });
        let fx = night.handle(Command::OverlayClosed);
        assert_eq!(disposed_sessions(&fx), vec![session]);
    }

    #[test]
    fn a_break_of_the_whole_couch_keeps_the_round() {
        let (mut night, session, a, b) = open_overlay_during_race(Some(false));
        night.handle(set_break(a, true));
        night.handle(set_break(b, true));
        night.handle(set_break(b, false));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");
        assert_eq!(night.snapshot().active_session.unwrap().id, session);
    }

    #[test]
    fn the_next_game_is_prepared_without_who_is_on_a_break() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        let ids: Vec<_> = night.snapshot().players.iter().map(|p| p.id).collect();
        night.handle(set_break(ids[1], true));
        let carried = night.carry();
        assert_eq!(carried.on_break, vec![ids[1]], "survives a host update");
        night.handle(Command::GameConnected {
            game: GameId::new("race"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("race")],
        });
        let prepared = |fx: &[Effect]| {
            fx.iter().find_map(|e| match e {
                Effect::ToGame {
                    command: GameCommand::Prepare { players, seats },
                    ..
                } => Some((
                    players.iter().map(|p| p.id).collect::<Vec<_>>(),
                    seats.iter().filter_map(|s| s.occupant.player_id()).count(),
                )),
                _ => None,
            })
        };
        assert_eq!(prepared(&fx), Some((vec![ids[0]], 1)));
        // Back before it started: they are in it.
        night.handle(Command::OverlayOpened);
        let fx = night.handle(set_break(ids[1], false));
        assert_eq!(prepared(&fx), Some((ids, 2)));
    }

    #[test]
    fn a_newcomer_waits_for_the_next_round_without_a_restart() {
        let (mut night, session, a, b) = open_overlay_during_race(Some(false));
        let fx = night.handle(join_cmd("C", None, None));
        assert_eq!(last_roster_player_ids(&fx, session), Some(vec![a, b]));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).is_empty(), "{fx:?}");
        assert_eq!(night.snapshot().active_session.unwrap().id, session);
    }

    #[test]
    fn traded_controllers_follow_their_people_in_a_fixed_round() {
        let (mut night, session, a, b) = open_overlay_during_race(Some(false));
        let fx = night.handle(Command::SwapSeats { a: 0, b: 1 });
        assert_eq!(last_roster_player_ids(&fx, session), Some(vec![b, a]));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).is_empty());
    }

    #[test]
    fn a_round_nobody_is_left_in_ends() {
        let (mut night, session, a, b) = open_overlay_during_race(Some(false));
        night.handle(Command::LeaveParty { player_id: a });
        night.handle(Command::LeaveParty { player_id: b });
        let fx = night.handle(Command::OverlayClosed);
        assert_eq!(disposed_sessions(&fx), vec![session]);
    }

    #[test]
    fn a_game_without_participation_still_gets_a_fresh_round() {
        let (mut night, session, _, b) = open_overlay_during_race(None);
        night.handle(Command::LeaveParty { player_id: b });
        let fx = night.handle(Command::OverlayClosed);
        assert_eq!(disposed_sessions(&fx), vec![session]);
    }

    #[test]
    fn playlist_move_preserves_play_and_rewarms_only_when_next_changes() {
        let mut night = GameNight::default();
        for game in ["a", "b", "c", "d"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b"), entry("c"), entry("d")],
        });
        let (_, active) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: active });
        let before = night.snapshot();
        let warm = before.warm_session.unwrap().id;
        let fx = night.handle(Command::MovePlaylistEntry {
            expected: before.playlist,
            from: 3,
            to: 2,
        });
        assert!(disposed_sessions(&fx).is_empty());
        assert_eq!(night.snapshot().warm_session.unwrap().id, warm);
        let expected = night.snapshot().playlist;
        let fx = night.handle(Command::MovePlaylistEntry {
            expected: expected.clone(),
            from: 0,
            to: 2,
        });
        assert_eq!(disposed_sessions(&fx), vec![warm]);
        let after = night.snapshot();
        assert_eq!(after.active_session.unwrap().id, active);
        assert_eq!(after.playlist.current, Some(2));
        assert_eq!(after.warm_session.unwrap().game, GameId::new("c"));
        let snapshot = night.snapshot();
        for (expected, from, to) in [(expected, 1, 0), (snapshot.playlist.clone(), 99, 0)] {
            let fx = night.handle(Command::MovePlaylistEntry { expected, from, to });
            assert!(matches!(fx.as_slice(), [Effect::Reject { .. }]));
            assert_eq!(night.snapshot(), snapshot);
        }
    }

    #[test]
    fn playlist_remove_keeps_active_and_updates_next_with_stale_guard() {
        let mut night = GameNight::default();
        for game in ["a", "b", "c"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b"), entry("c")],
        });
        let (_, active) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: active });
        let original = night.snapshot().playlist;
        let fx = night.handle(Command::RemovePlaylistEntry {
            expected: original.clone(),
            index: 1,
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::StateChanged)));
        let after = night.snapshot();
        assert_eq!(after.active_session.as_ref().unwrap().id, active);
        assert_eq!(after.warm_session.as_ref().unwrap().game, GameId::new("c"));
        assert_eq!(after.playlist.current, Some(0));
        let fx = night.handle(Command::RemovePlaylistEntry {
            expected: original,
            index: 0,
        });
        assert!(matches!(fx.as_slice(), [Effect::Reject { .. }]));
        assert_eq!(night.snapshot(), after);
        night.handle(Command::RemovePlaylistEntry {
            expected: after.playlist,
            index: 0,
        });
        assert_eq!(night.snapshot().active_session.unwrap().id, active);
        assert_eq!(night.snapshot().playlist.current, None);
        night.handle(Command::RemovePlaylistEntry {
            expected: night.snapshot().playlist,
            index: 0,
        });
        assert!(night.snapshot().playlist.entries.is_empty());
        assert!(night.snapshot().warm_session.is_none());
        assert_eq!(night.snapshot().active_session.unwrap().id, active);
    }

    #[test]
    fn removing_current_from_middle_keeps_its_successor_next() {
        let mut night = GameNight::default();
        for game in ["a", "b", "c"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b"), entry("c")],
        });
        let (_, active) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: active });
        night.handle(Command::MovePlaylistEntry {
            expected: night.snapshot().playlist,
            from: 0,
            to: 1,
        });
        let before = night.snapshot();
        let invalid = night.handle(Command::RemovePlaylistEntry {
            expected: before.playlist.clone(),
            index: 99,
        });
        assert!(matches!(invalid.as_slice(), [Effect::Reject { .. }]));
        assert_eq!(night.snapshot(), before);
        night.handle(Command::RemovePlaylistEntry {
            expected: before.playlist,
            index: 1,
        });
        let after = night.snapshot();
        assert_eq!(after.playlist.entries, vec![entry("b"), entry("c")]);
        assert_eq!(after.active_session.unwrap().id, active);
        assert_eq!(after.warm_session.unwrap().game, GameId::new("c"));
    }

    #[test]
    fn reordered_next_game_wins_over_player_count_recommendation() {
        let mut night = GameNight::default();
        let mut recommended = meta("b");
        recommended.best_players = Some(2);
        let mut moved = meta("c");
        moved.best_players = Some(4);
        night.set_library(vec![meta("a"), recommended, moved]);
        for name in ["one", "two"] {
            night.handle(join_cmd(name, None, None));
        }
        for game in ["a", "b", "c"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        night.handle(Command::SetPlaylist {
            entries: vec![entry("a"), entry("b"), entry("c")],
        });
        let first = night.snapshot().warm_session.unwrap().id;
        night.handle(Command::SessionReady { session: first });
        night.handle(Command::Next);
        let before = night.snapshot();
        assert_eq!(
            before.active_session.as_ref().unwrap().game,
            GameId::new("a")
        );
        let old_warm = before.warm_session.unwrap().id;
        let fx = night.handle(Command::MovePlaylistEntry {
            expected: before.playlist,
            from: 2,
            to: 1,
        });
        assert_eq!(disposed_sessions(&fx), vec![old_warm]);
        let after = night.snapshot();
        assert_eq!(after.active_session.unwrap().id, first);
        assert_eq!(after.warm_session.unwrap().game, GameId::new("c"));
        assert!(fx.iter().any(|e| matches!(e, Effect::StateChanged)));
    }

    #[test]
    fn three_players_never_warm_a_two_player_game() {
        let mut night = GameNight::default();
        let mut duo = meta("duo");
        duo.max_players = Some(2);
        let mut tank = meta("tank");
        tank.max_players = Some(4);
        night.set_library(vec![duo, tank]);
        for name in ["one", "two", "three"] {
            night.handle(join_cmd(name, None, None));
        }
        for game in ["duo", "tank"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("duo"), entry("tank")],
        });
        let (game, session) = prepared_session(&fx).unwrap();
        assert_eq!(game, GameId::new("tank"));
        night.handle(Command::SessionReady { session });
        let fx = night.handle(Command::PlayNext {
            game: GameId::new("duo"),
        });
        assert!(matches!(fx.as_slice(), [Effect::Reject { .. }]));
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("duo")],
        });
        assert!(prepared_session(&fx).is_none());
        assert!(night.snapshot().warming.is_none());
    }

    fn bind_all(night: &mut GameNight) -> Vec<gamenight_protocol::PlayerId> {
        let ids: Vec<_> = night.snapshot().players.iter().map(|p| p.id).collect();
        for (i, id) in ids.iter().enumerate() {
            night.handle(Command::BindController {
                player_id: *id,
                controller: format!("ordinal:{i}"),
            });
        }
        ids
    }

    #[test]
    fn phone_games_count_linked_phones_not_controllers() {
        let mut night = GameNight::default();
        let mut cards = meta("cards");
        cards.play_with = gamenight_protocol::PlayWith::Phone;
        cards.min_players = Some(2);
        let mut duo = meta("duo");
        duo.max_players = Some(2);
        night.set_library(vec![cards, duo]);
        for name in ["one", "two", "three"] {
            night.handle(join_cmd(name, None, None));
        }
        let ids = bind_all(&mut night);
        for game in ["cards", "duo"] {
            night.handle(Command::GameConnected {
                game: GameId::new(game),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("cards"), entry("duo")],
        });
        assert!(prepared_session(&fx).is_none(), "no phones, three pads");

        let fx = night.handle(Command::SetPhones {
            players: vec![ids[0]],
        });
        assert!(prepared_session(&fx).is_none(), "one phone is not two");
        let fx = night.handle(Command::SetPhones {
            players: vec![ids[0], ids[2]],
        });
        let (game, _) = prepared_session(&fx).unwrap();
        assert_eq!(game, GameId::new("cards"));
        assert_eq!(night.snapshot().phones.len(), 2);
    }

    #[test]
    fn phone_only_players_skip_controller_games_and_votes() {
        let mut night = GameNight::default();
        let mut duo = meta("duo");
        duo.max_players = Some(2);
        night.set_library(vec![duo.clone()]);
        night.handle(join_cmd("one", None, None));
        night.handle(join_cmd("two", None, None));
        bind_all(&mut night);
        night.handle(join_cmd("phone", None, None));
        let phone = night.snapshot().players[2].id;
        night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("duo")],
        });
        assert!(prepared_session(&fx).is_none(), "three without phones");
        let fx = night.handle(Command::SetPhones {
            players: vec![phone],
        });
        let (game, _) = prepared_session(&fx).unwrap();
        assert_eq!(game, GameId::new("duo"));
        let seats = fx
            .iter()
            .find_map(|e| match e {
                Effect::ToGame {
                    command: GameCommand::Prepare { seats, .. },
                    ..
                } => Some(seats.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            !seats.iter().any(|s| s.occupant.player_id() == Some(phone)),
            "a pad game gets no seat for a phone-only player"
        );
        let party = night.snapshot();
        let seat = party
            .seats
            .iter()
            .find(|s| s.occupant.player_id() == Some(phone))
            .unwrap();
        assert!(!night.voters().contains(&phone));
        assert_eq!(
            duo.shortfall(&party.seats, &party.phones),
            None,
            "{seat:?} is phone-only"
        );
    }

    #[test]
    fn resume_reprepares_tanks_for_a_third_player() {
        let mut night = GameNight::default();
        night.handle(join_cmd("one", None, None));
        night.handle(join_cmd("two", None, None));
        night.handle(Command::GameConnected {
            game: GameId::new("tank"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("tank")],
        });
        let (_, old) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: old });
        night.handle(Command::OverlayOpened);
        night.handle(join_cmd("three", None, None));
        let fx = night.handle(Command::OverlayClosed);
        assert!(disposed_sessions(&fx).contains(&old));
        let (_, fresh) = prepared_session(&fx).unwrap();
        assert_ne!(fresh, old);
        assert!(fx.iter().any(|effect| matches!(effect, Effect::ToGame { command: GameCommand::Prepare { seats, .. }, .. } if seats.iter().filter(|s| !s.occupant.is_empty()).count() == 3)));
        night.handle(Command::SessionReady { session: fresh });
        assert_eq!(night.snapshot().active_session.unwrap().id, fresh);
    }

    #[test]
    fn round_completion_keeps_current_game_and_preloaded_next() {
        let (mut night, session) = night_in_progress();
        let before = night.snapshot();
        for rounds in 1..=3 {
            let fx = night.handle(Command::SessionFinished { session });
            let after = night.snapshot();
            assert_eq!(
                after
                    .active_session
                    .as_ref()
                    .unwrap()
                    .diagnostics
                    .rounds_reported,
                rounds
            );
            assert_eq!(after.active_session.as_ref().unwrap().id, session);
            assert_eq!(
                after.active_session.as_ref().unwrap().phase,
                SessionPhase::Running
            );
            assert_eq!(
                after.warm_session.as_ref().map(|s| s.id),
                before.warm_session.as_ref().map(|s| s.id)
            );
            assert_eq!(after.overlay_open, before.overlay_open);
            assert!(fx.iter().all(|e| matches!(e, Effect::StateChanged)));
        }
    }

    #[test]
    fn lifecycle_diagnostics_exclude_preload_pause_and_host_sleep() {
        let (mut night, _) = night_in_progress();
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        night.handle(Command::QueueNext {
            game: GameId::new("g2"),
        });
        night.handle(Command::PresenceTick {
            elapsed: std::time::Duration::from_secs(1),
        });
        let snapshot = night.snapshot();
        assert_eq!(snapshot.active_session.unwrap().diagnostics.active_ms, 1000);
        assert_eq!(snapshot.warm_session.unwrap().diagnostics.active_ms, 0);
        night.handle(Command::Pause);
        night.handle(Command::PresenceTick {
            elapsed: std::time::Duration::from_secs(1),
        });
        let d = night.snapshot().active_session.unwrap().diagnostics;
        assert_eq!((d.active_ms, d.paused_ms), (1000, 1000));
        night.handle(Command::Resume);
        night.handle(Command::PresenceTick {
            elapsed: std::time::Duration::from_secs(600),
        });
        assert_eq!(
            night
                .snapshot()
                .active_session
                .unwrap()
                .diagnostics
                .active_ms,
            3000
        );
    }

    #[test]
    fn a_room_nobody_touches_for_hours_closes_by_itself() {
        let (mut night, session) = night_in_progress();
        let tick = |night: &mut GameNight, minutes: u64| {
            night.handle(Command::PresenceTick {
                elapsed: std::time::Duration::from_secs(minutes * 60),
            })
        };
        tick(&mut night, 170);
        // A press anywhere keeps the room open for another three hours.
        night.handle(Command::ControllerInput {
            game: None,
            session: None,
            controller: "ordinal:0".into(),
        });
        tick(&mut night, 170);
        assert!(!night.snapshot().players.is_empty());
        // A game finishing rounds on its own is not someone playing.
        night.handle(Command::SessionFinished { session });
        let fx = tick(&mut night, 11);
        assert!(fx.iter().any(|e| matches!(e, Effect::RoomClosed)));
        assert!(fx.contains(&Effect::HostIdle), "the host quits too");
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::ToGame { session: s, command: GameCommand::Dispose, .. } if *s == session
        )));
        let after = night.snapshot();
        assert!(after.players.is_empty());
        assert!(after.seats.iter().all(|s| s.occupant.is_empty()));
        assert!(after.active_session.is_none());
        // An empty room has nothing to close, but a host nobody touched
        // still quits: a lobby left on screen keeps the computer busy too.
        let fx = tick(&mut night, 200);
        assert!(!fx.iter().any(|e| matches!(e, Effect::RoomClosed)));
        assert!(fx.contains(&Effect::HostIdle));
        // An update restart keeps counting.
        night.handle(join_cmd("B", None, None));
        tick(&mut night, 120);
        let mut restarted = GameNight::default();
        restarted.restore(night.carry());
        let fx = tick(&mut restarted, 61);
        assert!(fx.iter().any(|e| matches!(e, Effect::RoomClosed)));
    }

    #[test]
    fn performance_requires_current_game_session_and_increasing_valid_counters() {
        let (mut night, session) = night_in_progress();
        let sample = gamenight_protocol::PerformanceSample {
            frames: 600,
            elapsed_us: 10000000,
            slow_frames: 1,
            max_frame_us: 40000,
            ..Default::default()
        };
        let rejected = |fx: Vec<Effect>| fx.iter().any(|e| matches!(e, Effect::Reject { .. }));
        assert!(rejected(night.handle(Command::Performance {
            game: GameId::new("other"),
            session,
            sample: sample.clone()
        })));
        assert!(rejected(night.handle(Command::Performance {
            game: GameId::new("g1"),
            session: SessionId::new(),
            sample: sample.clone()
        })));
        assert!(!rejected(night.handle(Command::Performance {
            game: GameId::new("g1"),
            session,
            sample: sample.clone()
        })));
        assert!(rejected(night.handle(Command::Performance {
            game: GameId::new("g1"),
            session,
            sample: sample.clone()
        })));
        let mut bad = sample.clone();
        bad.gpu = "line\nbreak".into();
        bad.frames += 1;
        bad.elapsed_us += 16667;
        assert!(rejected(night.handle(Command::Performance {
            game: GameId::new("g1"),
            session,
            sample: bad
        })));
        night.handle(Command::Pause);
        let mut newer = sample.clone();
        newer.frames += 60;
        newer.elapsed_us += 1000000;
        assert!(rejected(night.handle(Command::Performance {
            game: GameId::new("g1"),
            session,
            sample: newer
        })));
        assert_eq!(
            night
                .snapshot()
                .active_session
                .unwrap()
                .diagnostics
                .performance,
            Some(sample)
        );
    }

    #[test]
    fn controller_binding_has_only_one_owner() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Joep", Some(0), None));
        night.handle(join_cmd("Falcon", Some(1), None));
        let players = night.snapshot().players;
        for player in &players {
            night.handle(Command::BindController {
                player_id: player.id,
                controller: "ordinal:0".into(),
            });
        }
        let party = night.snapshot();
        let owners: Vec<_> = party
            .seats
            .iter()
            .filter(|s| s.controller.as_deref() == Some("ordinal:0"))
            .collect();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].occupant.player_id(), Some(players[1].id));
    }

    #[test]
    fn controller_binding_is_sent_with_the_named_player_to_the_game() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Ada", Some(0), None));
        let player_id = night.snapshot().players[0].id;
        night.handle(Command::GameConnected {
            game: GameId::new("tank"),
        });
        night.handle(Command::SetPlaylist {
            entries: vec![entry("tank")],
        });
        let fx = night.handle(Command::BindController {
            player_id,
            controller: "ordinal:2".into(),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::ToGame { command: GameCommand::Prepare { seats, players }, .. }
            if seats[0].controller.as_deref() == Some("ordinal:2") && seats[0].occupant.player_id() == Some(player_id) && players[0].name == "Ada")));
    }

    /// The whole MVP evening: two games connect, playlist set, first game
    /// auto-starts, "Next" transitions instantly, the previous game is
    /// disposed and the following one warms.
    #[test]
    fn full_night_flow() {
        let mut night = GameNight::default();

        night.handle(join_cmd("Ada", None, None));
        night.handle(join_cmd("Joep", None, None));

        night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("duck-game"),
        });

        // Playlist set: towerfall should start warming immediately.
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("towerfall"), entry("duck-game")],
        });
        let (game, warm1) = prepared_session(&fx).expect("towerfall warms");
        assert_eq!(game, GameId::new("towerfall"));

        // Warm session ready + no active game => auto-start, and duck-game
        // begins warming behind it.
        let fx = night.handle(Command::SessionReady { session: warm1 });
        assert_eq!(started_session(&fx), Some(warm1));
        let (game2, warm2) = prepared_session(&fx).expect("duck-game warms next");
        assert_eq!(game2, GameId::new("duck-game"));

        let snap = night.snapshot();
        assert_eq!(snap.active_session.as_ref().unwrap().id, warm1);
        assert_eq!(snap.active_session.unwrap().phase, SessionPhase::Running);
        assert_eq!(snap.warm_session.unwrap().phase, SessionPhase::Preparing);
        assert_eq!(snap.playlist.current, Some(0));

        // Next pressed before warm is ready: transition is pending...
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), None);
        // ...and fires the instant duck-game reports ready.
        let fx = night.handle(Command::SessionReady { session: warm2 });
        assert_eq!(started_session(&fx), Some(warm2));
        assert_eq!(disposed_sessions(&fx), vec![warm1]);
        // The playlist wraps: towerfall warms again for later.
        let (game3, _warm3) = prepared_session(&fx).expect("towerfall re-warms");
        assert_eq!(game3, GameId::new("towerfall"));

        let snap = night.snapshot();
        assert_eq!(snap.history, vec![GameId::new("towerfall")]);
        assert_eq!(snap.playlist.current, Some(1));
    }

    #[test]
    fn finish_opens_vote_and_consensus_transitions() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        let snap = night.snapshot();
        let (a, b) = (snap.players[0].id, snap.players[1].id);

        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });

        // Match over: vote opens instead of a transition.
        let fx = night.handle(Command::SessionFinished { session: s1 });
        assert_eq!(started_session(&fx), None);
        assert!(night.snapshot().vote.decided.is_none());

        night.handle(Command::Vote {
            player_id: a,
            option: VoteOption::NextGame,
        });
        let fx = night.handle(Command::Vote {
            player_id: b,
            option: VoteOption::NextGame,
        });
        // Consensus: g2 starts, g1's session is disposed.
        assert_eq!(started_session(&fx), Some(s2));
        assert_eq!(disposed_sessions(&fx), vec![s1]);
    }

    #[test]
    fn replay_creates_fresh_session_of_same_game() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Solo", None, None));
        let player = night.snapshot().players[0].id;

        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });
        night.handle(Command::SessionFinished { session: s1 });

        // Solo player votes replay: instant consensus. The warm g2 session is
        // scrapped, g1's finished session is disposed to free the process, and
        // a fresh g1 session warms.
        let fx = night.handle(Command::Vote {
            player_id: player,
            option: VoteOption::Replay,
        });
        let disposed = disposed_sessions(&fx);
        assert!(disposed.contains(&s2), "warm g2 scrapped");
        assert!(disposed.contains(&s1), "old g1 disposed");
        let (game, s1b) = prepared_session(&fx).expect("fresh g1 warms");
        assert_eq!(game, GameId::new("g1"));
        assert_ne!(s1b, s1, "replay is a new session");

        // When it's ready it starts right away.
        let fx = night.handle(Command::SessionReady { session: s1b });
        assert_eq!(started_session(&fx), Some(s1b));
    }

    #[test]
    fn quit_vote_ends_the_party() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        let a = night.snapshot().players[0].id;
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });
        night.handle(Command::SessionFinished { session: s1 });

        let fx = night.handle(Command::Vote {
            player_id: a,
            option: VoteOption::Quit,
        });
        assert!(fx.contains(&Effect::PartyOver));
        assert_eq!(disposed_sessions(&fx), vec![s1]);
        let snap = night.snapshot();
        assert!(snap.active_session.is_none());
        assert!(snap.warm_session.is_none());
    }

    #[test]
    fn single_game_playlist_can_roll_forever() {
        // One entry, one process: Next must dispose the active session first,
        // then warm a fresh one on the same process.
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("only"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("only")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });

        let fx = night.handle(Command::Next);
        assert_eq!(disposed_sessions(&fx), vec![s1]);
        let (_, s2) = prepared_session(&fx).expect("same game warms again");
        assert_ne!(s2, s1);
        let fx = night.handle(Command::SessionReady { session: s2 });
        assert_eq!(started_session(&fx), Some(s2));
    }

    #[test]
    fn round_completion_without_players_does_not_autoplay() {
        // Even bots-only rounds must wait for an explicit game switch.
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });

        let fx = night.handle(Command::SessionFinished { session: s1 });
        assert_eq!(started_session(&fx), None);
        assert_eq!(night.snapshot().active_session.unwrap().id, s1);
    }

    #[test]
    fn joining_fills_first_free_seat_and_leaving_clears_it() {
        let mut night = GameNight::new(2);
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        night.handle(join_cmd("C", None, None));
        let snap = night.snapshot();
        assert_eq!(snap.players.len(), 3);
        let a = snap.players[0].id;
        assert_eq!(snap.seats[0].occupant.player_id(), Some(a));
        // C found no free seat: joined as spectator.
        assert!(snap
            .seats
            .iter()
            .all(|s| s.occupant.player_id() != Some(snap.players[2].id)));

        night.handle(Command::LeaveParty { player_id: a });
        let snap = night.snapshot();
        assert_eq!(snap.players.len(), 2);
        assert!(snap.seats[0].occupant.is_empty());
    }

    /// A running night with one active session, for overlay/seat tests.
    fn night_in_progress() -> (GameNight, SessionId) {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });
        assert_eq!(
            night.snapshot().active_session.unwrap().phase,
            SessionPhase::Running
        );
        (night, s1)
    }

    #[test]
    fn only_the_running_game_in_front_rumbles_its_own_seats() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        let player = night.snapshot().players[0].id;
        night.handle(Command::BindController {
            player_id: player,
            controller: "ordinal:3".into(),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let g1 = GameId::new("g1");
        assert_eq!(night.rumble_target(&g1, s1, 0), None, "not started yet");
        night.handle(Command::SessionReady { session: s1 });
        assert_eq!(
            night.rumble_target(&g1, s1, 0).as_deref(),
            Some("ordinal:3")
        );
        assert_eq!(night.rumble_target(&g1, s1, 1), None, "no pad on seat 1");
        assert_eq!(night.rumble_target(&GameId::new("other"), s1, 0), None);
        night.handle(Command::OverlayOpened);
        assert_eq!(
            night.rumble_target(&g1, s1, 0),
            None,
            "paused for the lobby"
        );
    }

    fn pause_effect(fx: &[Effect]) -> bool {
        fx.iter().any(|e| {
            matches!(
                e,
                Effect::ToGame {
                    command: GameCommand::Pause,
                    ..
                }
            )
        })
    }

    fn resume_effect(fx: &[Effect]) -> bool {
        fx.iter().any(|e| {
            matches!(
                e,
                Effect::ToGame {
                    command: GameCommand::Resume,
                    ..
                }
            )
        })
    }

    #[test]
    fn opening_overlay_pauses_and_closing_resumes() {
        let (mut night, _s1) = night_in_progress();

        let fx = night.handle(Command::OverlayOpened);
        assert!(pause_effect(&fx), "opening the overlay pauses the game");
        let snap = night.snapshot();
        assert!(snap.overlay_open);
        assert_eq!(snap.active_session.unwrap().phase, SessionPhase::Paused);

        // Opening again (second screen) is idempotent: no double pause.
        let fx = night.handle(Command::OverlayOpened);
        assert!(!pause_effect(&fx));

        let fx = night.handle(Command::OverlayClosed);
        assert!(resume_effect(&fx), "closing the overlay resumes");
        let snap = night.snapshot();
        assert!(!snap.overlay_open);
        assert_eq!(snap.active_session.unwrap().phase, SessionPhase::Running);
    }

    #[test]
    fn picking_up_a_profile_in_the_lobby_updates_the_running_game() {
        let (mut night, s1) = night_in_progress();
        let a = night.snapshot().players[0].id;
        night.handle(Command::OverlayOpened);
        // What a profile pickup sends: same player, new name, face, colour
        // and profile.
        let mut fx = night.handle(Command::RenamePlayer {
            player_id: a,
            name: "Joep".into(),
        });
        fx.extend(night.handle(Command::SetPlayerAvatar {
            player_id: a,
            avatar: "face".into(),
        }));
        fx.extend(night.handle(Command::SetPlayerColor {
            player_id: a,
            color: "#123456".into(),
        }));
        let updates: Vec<_> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::ToGame {
                    session,
                    command: GameCommand::PlayersUpdated { players },
                    ..
                } if *session == s1 => Some(players.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(updates.len(), 3, "every change reaches the game: {fx:?}");
        let last = &updates[2][0];
        assert_eq!(last.name, "Joep");
        assert_eq!(last.avatar.as_deref(), Some("face"));
        assert_eq!(last.color.as_deref(), Some("#123456"));
        let fx = night.handle(Command::SetPlayerProfile {
            player_id: a,
            profile: Some("local:joep".into()),
        });
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::ToGame { session, command: GameCommand::PlayersUpdated { .. }, .. } if *session == s1
        )));

        let fx = night.handle(Command::OverlayClosed);
        assert!(resume_effect(&fx), "back in the same round: {fx:?}");
        assert!(!fx.iter().any(|e| matches!(
            e,
            Effect::ToGame { session, command: GameCommand::Dispose, .. } if *session == s1
        )));
        assert_eq!(night.snapshot().active_session.unwrap().id, s1);
    }

    #[test]
    fn moving_on_the_couch_updates_the_running_game() {
        let mut night = GameNight::default();
        for name in ["A", "B", "C"] {
            night.handle(join_cmd(name, None, None));
        }
        let couch = |night: &GameNight| -> Vec<(String, Option<u8>)> {
            night
                .snapshot()
                .players
                .iter()
                .map(|p| (p.name.clone(), p.couch))
                .collect()
        };
        // Newcomers sit down on the right.
        assert_eq!(
            couch(&night),
            [
                ("A".into(), Some(0)),
                ("B".into(), Some(1)),
                ("C".into(), Some(2))
            ]
        );
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });
        let c = night.snapshot().players[2].id;
        night.handle(Command::OverlayOpened);

        let fx = night.handle(Command::SetCouchPosition {
            player_id: c,
            position: 0,
        });
        assert_eq!(
            couch(&night),
            [
                ("A".into(), Some(1)),
                ("B".into(), Some(2)),
                ("C".into(), Some(0))
            ]
        );
        let update = fx.iter().find_map(|e| match e {
            Effect::ToGame {
                session,
                command: GameCommand::PlayersUpdated { players },
                ..
            } if *session == s1 => Some(players.clone()),
            _ => None,
        });
        let update = update.expect("the running game hears the new places");
        assert_eq!(
            update.iter().map(|p| p.couch).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(0)]
        );

        // Past the end is the rightmost place; the same place again is no change.
        night.handle(Command::SetCouchPosition {
            player_id: c,
            position: 9,
        });
        assert_eq!(couch(&night)[2].1, Some(2));
        let fx = night.handle(Command::SetCouchPosition {
            player_id: c,
            position: 2,
        });
        assert!(!fx.iter().any(|e| matches!(e, Effect::StateChanged)));

        // Same people in the same seats: the round goes on.
        let fx = night.handle(Command::OverlayClosed);
        assert!(resume_effect(&fx), "back in the same round: {fx:?}");
        assert_eq!(night.snapshot().active_session.unwrap().id, s1);

        // Leaving closes the gap.
        let a = night.snapshot().players[0].id;
        night.handle(Command::LeaveParty { player_id: a });
        assert_eq!(
            couch(&night),
            [("B".into(), Some(0)), ("C".into(), Some(1))]
        );
    }

    #[test]
    fn closing_overlay_keeps_explicit_pause() {
        let (mut night, _s1) = night_in_progress();
        // Someone paused on purpose, then browsed the overlay.
        night.handle(Command::Pause);
        night.handle(Command::OverlayOpened);
        let fx = night.handle(Command::OverlayClosed);
        assert!(
            !resume_effect(&fx),
            "closing the overlay must not undo an explicit pause"
        );
        assert_eq!(
            night.snapshot().active_session.unwrap().phase,
            SessionPhase::Paused
        );
    }

    #[test]
    fn transition_closes_the_overlay() {
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });

        // Overlay is open (game paused); skipping from it lands everyone in
        // the next game with the overlay gone.
        night.handle(Command::OverlayOpened);
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(s2));
        let snap = night.snapshot();
        assert!(!snap.overlay_open, "transition closes the overlay");
        assert_eq!(snap.active_session.unwrap().phase, SessionPhase::Running);

        // And the pause the overlay held on the old session is forgotten:
        // closing the overlay again later must not resume anything.
        let fx = night.handle(Command::OverlayClosed);
        assert!(!resume_effect(&fx));
    }

    #[test]
    fn round_completion_during_pause_preserves_resume() {
        // The game reported finished in the same instant the overlay pause
        // was in flight: the finish wins and the vote opens.
        let (mut night, s1) = night_in_progress();
        night.handle(Command::OverlayOpened);
        let fx = night.handle(Command::SessionFinished { session: s1 });
        assert!(!matches!(fx[0], Effect::Reject { .. }));
        assert_eq!(
            night.snapshot().active_session.unwrap().phase,
            SessionPhase::Paused
        );
        // Closing the lobby resumes the same game, including its results screen.
        let fx = night.handle(Command::OverlayClosed);
        assert!(resume_effect(&fx));
    }

    #[test]
    fn growing_the_playlist_mid_game_warms_the_new_entry() {
        // Start the night with a single-game playlist, then append a second
        // game while the first is playing: it should start warming.
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });

        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (g, s2) = prepared_session(&fx).expect("g2 warms after append");
        assert_eq!(g, GameId::new("g2"));
        assert_eq!(
            night.snapshot().playlist.current,
            Some(0),
            "pointer re-anchored"
        );

        // Skip is pending until g2 reports ready, then fires.
        night.handle(Command::Next);
        let fx = night.handle(Command::SessionReady { session: s2 });
        assert_eq!(started_session(&fx), Some(s2));
    }

    #[test]
    fn play_next_aims_the_warm_slot_at_a_queued_game() {
        // Playlist g1, g2, g3 — while g1 plays, g2 warms. "Play next: g3"
        // scraps the warm g2 session and warms g3 instead.
        let mut night = GameNight::default();
        for g in ["g1", "g2", "g3"] {
            night.handle(Command::GameConnected {
                game: GameId::new(g),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2"), entry("g3")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (g, s2) = prepared_session(&fx).unwrap();
        assert_eq!(g, GameId::new("g2"));

        let fx = night.handle(Command::PlayNext {
            game: GameId::new("g3"),
        });
        assert_eq!(disposed_sessions(&fx), vec![s2], "warm g2 scrapped");
        let (g, s3) = prepared_session(&fx).expect("g3 warms instead");
        assert_eq!(g, GameId::new("g3"));

        // Skip lands on g3, not g2: the pick sits right after g1.
        night.handle(Command::SessionReady { session: s3 });
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(s3));
        let after = night.snapshot().playlist;
        assert_eq!(after.current, Some(1));
        assert_eq!(after.entries[1].game, GameId::new("g3"));
    }

    #[test]
    fn play_next_inserts_a_library_game_into_the_playlist() {
        // g9 is on the shelf but not in the playlist: play-next inserts it
        // right after the current entry, with its proper title.
        let mut night = GameNight::default();
        night.set_library(vec![gamenight_protocol::GameMeta {
            id: GameId::new("g9"),
            title: "The Niner".into(),
            beta: false,
            version: None,
            tagline: None,
            cover: None,
            icon: None,
            screenshot: None,
            live_screenshot: None,
            color: None,
            emoji: None,
            players: None,
            min_players: None,
            max_players: None,
            best_players: None,
            play_with: Default::default(),
            min_phones: None,
            launch: None,
        }]);
        for g in ["g1", "g2", "g9"] {
            night.handle(Command::GameConnected {
                game: GameId::new(g),
            });
        }
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();

        let fx = night.handle(Command::PlayNext {
            game: GameId::new("g9"),
        });
        assert_eq!(disposed_sessions(&fx), vec![s2], "shifted warm scrapped");
        let (g, s9) = prepared_session(&fx).expect("g9 warms");
        assert_eq!(g, GameId::new("g9"));

        let snap = night.snapshot();
        let titles: Vec<_> = snap
            .playlist
            .entries
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, vec!["G1", "The Niner", "G2"]);

        night.handle(Command::SessionReady { session: s9 });
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(s9));
        assert_eq!(snap.library[0].title, "The Niner");
    }

    #[test]
    fn warming_a_disconnected_launchable_game_asks_for_a_launch() {
        let mut night = GameNight::default();
        night.set_library(vec![
            gamenight_protocol::GameMeta {
                id: GameId::new("launchable"),
                title: "Launchable".into(),
                beta: false,
                version: None,
                tagline: None,
                cover: None,
                icon: None,
                screenshot: None,
                live_screenshot: None,
                color: None,
                emoji: None,
                players: None,
                min_players: None,
                max_players: None,
                best_players: None,
                play_with: Default::default(),
                min_phones: None,
                launch: Some(gamenight_protocol::LaunchSpec {
                    command: "/games/launchable".into(),
                    args: vec![],
                    cwd: None,
                    env: Default::default(),
                }),
            },
            gamenight_protocol::GameMeta {
                id: GameId::new("manual"),
                title: "Manual".into(),
                beta: false,
                version: None,
                tagline: None,
                cover: None,
                icon: None,
                screenshot: None,
                live_screenshot: None,
                color: None,
                emoji: None,
                players: None,
                min_players: None,
                max_players: None,
                best_players: None,
                play_with: Default::default(),
                min_phones: None,
                launch: None,
            },
        ]);

        // No process connected: the launchable game asks for a spawn...
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("launchable")],
        });
        assert!(fx.contains(&Effect::Launch {
            game: GameId::new("launchable")
        }));
        assert!(prepared_session(&fx).is_none(), "cannot warm yet");

        // ...a game with no launch spec just waits...
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("manual")],
        });
        assert!(!fx.iter().any(|e| matches!(e, Effect::Launch { .. })));

        // ...and once the launched process connects, warming proceeds.
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("launchable")],
        });
        assert!(fx.contains(&Effect::Launch {
            game: GameId::new("launchable")
        }));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("launchable"),
        });
        let (g, _) = prepared_session(&fx).expect("warms on connect");
        assert_eq!(g, GameId::new("launchable"));
    }

    #[test]
    fn play_next_with_nothing_playing_starts_the_night() {
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        // Empty playlist, no active game: play-next is "start here".
        let fx = night.handle(Command::PlayNext {
            game: GameId::new("g1"),
        });
        let (_, s1) = prepared_session(&fx).expect("g1 warms from scratch");
        let fx = night.handle(Command::SessionReady { session: s1 });
        assert_eq!(started_session(&fx), Some(s1));
    }

    #[test]
    fn swap_seats_trades_occupants() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        let snap = night.snapshot();
        let (a, b) = (snap.players[0].id, snap.players[1].id);

        night.handle(Command::SwapSeats { a: 0, b: 1 });
        let snap = night.snapshot();
        assert_eq!(snap.seats[0].occupant.player_id(), Some(b));
        assert_eq!(snap.seats[1].occupant.player_id(), Some(a));

        // Swapping with an empty seat moves the player over.
        night.handle(Command::SwapSeats { a: 1, b: 3 });
        let snap = night.snapshot();
        assert!(snap.seats[1].occupant.is_empty());
        assert_eq!(snap.seats[3].occupant.player_id(), Some(a));

        let fx = night.handle(Command::SwapSeats { a: 0, b: 9 });
        assert!(matches!(fx[0], Effect::Reject { .. }));
    }

    #[test]
    fn join_prefers_requested_seat() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", Some(2), None));
        let snap = night.snapshot();
        let a = snap.players[0].id;
        assert_eq!(snap.seats[2].occupant.player_id(), Some(a));

        // Taken seat falls back to the first free one.
        night.handle(join_cmd("B", Some(2), None));
        let snap = night.snapshot();
        assert_eq!(snap.seats[0].occupant.player_id(), Some(snap.players[1].id));
    }

    #[test]
    fn reassigning_a_player_moves_them() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        let a = night.snapshot().players[0].id;
        night.handle(Command::AssignSeat {
            seat: 3,
            occupant: SeatOccupant::Local { player_id: a },
        });
        let snap = night.snapshot();
        assert!(snap.seats[0].occupant.is_empty());
        assert_eq!(snap.seats[3].occupant.player_id(), Some(a));

        let fx = night.handle(Command::AssignSeat {
            seat: 9,
            occupant: SeatOccupant::Ai,
        });
        assert!(matches!(fx[0], Effect::Reject { .. }));
    }

    #[test]
    fn holdout_leaving_completes_the_vote() {
        let mut night = GameNight::default();
        night.handle(join_cmd("A", None, None));
        night.handle(join_cmd("B", None, None));
        let snap = night.snapshot();
        let (a, b) = (snap.players[0].id, snap.players[1].id);
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });
        night.handle(Command::SessionFinished { session: s1 });

        night.handle(Command::Vote {
            player_id: a,
            option: VoteOption::NextGame,
        });
        // B never votes and walks out: A's vote is now unanimous.
        let fx = night.handle(Command::LeaveParty { player_id: b });
        assert_eq!(
            started_session(&fx),
            None,
            "do not start the stale two-person session"
        );
        assert!(disposed_sessions(&fx).contains(&s2));
        let (_, replacement) = prepared_session(&fx).expect("prepare the remaining player");
        let fx = night.handle(Command::SessionReady {
            session: replacement,
        });
        assert_eq!(
            started_session(&fx),
            Some(replacement),
            "the unanimous vote still advances"
        );
    }

    #[test]
    fn active_game_crash_rolls_to_warm_session() {
        let mut night = GameNight::default();
        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("g2"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1"), entry("g2")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        let fx = night.handle(Command::SessionReady { session: s1 });
        let (_, s2) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s2 });

        // g1's process dies mid-game: the night continues on g2.
        let fx = night.handle(Command::GameDisconnected {
            game: GameId::new("g1"),
        });
        assert_eq!(started_session(&fx), Some(s2));
        assert_eq!(night.snapshot().history, vec![GameId::new("g1")]);
    }

    #[test]
    fn stale_session_ids_are_rejected() {
        let mut night = GameNight::default();
        let fx = night.handle(Command::SessionReady {
            session: SessionId::new(),
        });
        assert!(matches!(fx[0], Effect::Reject { .. }));
        let fx = night.handle(Command::SessionFinished {
            session: SessionId::new(),
        });
        assert!(matches!(fx[0], Effect::Reject { .. }));
    }

    #[test]
    fn spectator_votes_are_ignored() {
        let mut night = GameNight::new(1);
        night.handle(join_cmd("Seated", None, None));
        night.handle(join_cmd("Spec", None, None));
        let snap = night.snapshot();
        let spectator = snap.players[1].id;

        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });
        night.handle(Command::SessionFinished { session: s1 });

        let fx = night.handle(Command::Vote {
            player_id: spectator,
            option: VoteOption::Quit,
        });
        assert!(!fx.contains(&Effect::PartyOver));
    }

    // -- match settings ------------------------------------------------------

    use gamenight_protocol::{SettingKind, SettingSpec, SettingValue};

    fn toggle(key: &str, default: bool) -> SettingSpec {
        SettingSpec {
            scope: Default::default(),
            key: key.into(),
            label: key.to_uppercase(),
            description: None,
            kind: SettingKind::Toggle { default },
        }
    }

    fn setting_pushed(fx: &[Effect]) -> Option<(&GameId, &str, &SettingValue)> {
        fx.iter().find_map(|e| match e {
            Effect::SettingChanged { game, key, value } => Some((game, key.as_str(), value)),
            _ => None,
        })
    }

    fn sensitivity() -> SettingSpec {
        SettingSpec {
            scope: gamenight_protocol::SettingScope::Player,
            key: "sensitivity".into(),
            label: "Stick sensitivity %".into(),
            description: None,
            kind: SettingKind::Number {
                default: 100,
                min: 40,
                max: 250,
            },
        }
    }

    fn player_values(fx: &[Effect], who: gamenight_protocol::PlayerId) -> Option<&SettingValue> {
        fx.iter().rev().find_map(|e| match e {
            Effect::PlayerSettings {
                player_id, values, ..
            } if *player_id == who => values.get("sensitivity"),
            _ => None,
        })
    }

    #[test]
    fn player_data_is_revisioned_and_follows_the_profile() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Ada", Some(0), None));
        let ada = night.snapshot().players[0].id;
        let spells = GameId::new("spellstorm");
        let save = |night: &mut GameNight, data: serde_json::Value, expected: Option<u64>| {
            night.handle(Command::SavePlayerData {
                game: GameId::new("spellstorm"),
                player_id: ada,
                data,
                expected_revision: expected,
            })
        };

        // A guest's progress is kept tonight but not stored.
        let fx = save(&mut night, serde_json::json!({"spells": ["fire"]}), Some(0));
        assert!(fx
            .iter()
            .any(|e| matches!(e, Effect::PlayerData { revision: 1, .. })));
        assert!(!fx
            .iter()
            .any(|e| matches!(e, Effect::PlayerDataStored { .. })));

        // A stale write is refused; a current one moves the revision on.
        let fx = save(&mut night, serde_json::json!({"spells": []}), Some(0));
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
        let fx = save(
            &mut night,
            serde_json::json!({"spells": ["fire", "ice"]}),
            Some(1),
        );
        assert!(fx
            .iter()
            .any(|e| matches!(e, Effect::PlayerData { revision: 2, .. })));
        let fx = save(&mut night, serde_json::json!("x".repeat(70 * 1024)), None);
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));

        // Signing in takes the guest's progress along and stores it.
        let fx = night.handle(Command::SetPlayerProfile {
            player_id: ada,
            profile: Some("account:ada".into()),
        });
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::PlayerDataStored { owner, .. } if owner == "account:ada"
        )));
        let saved = night
            .saved_player_data("account:ada", &spells)
            .unwrap()
            .clone();
        assert_eq!(saved.revision, 2);

        // Another night: it comes back once the profile is picked up.
        let mut later = GameNight::default();
        let mut store = PlayerDataStore::new();
        store
            .entry("account:ada".into())
            .or_default()
            .insert("spellstorm".into(), saved.clone());
        later.load_player_data(store);
        later.handle(join_cmd("Ada", Some(0), None));
        let again = later.snapshot().players[0].id;
        assert!(later.player_data(&spells, again).is_none());
        later.handle(Command::SetPlayerProfile {
            player_id: again,
            profile: Some("account:ada".into()),
        });
        assert_eq!(later.player_data(&spells, again), Some(&saved));
    }

    #[test]
    fn progress_synced_from_another_device_reaches_the_game() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Ada", Some(0), None));
        let ada = night.snapshot().players[0].id;
        night.handle(Command::SetPlayerProfile {
            player_id: ada,
            profile: Some("account:ada".into()),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("spellstorm"),
        });
        let synced = |revision: u64| {
            let mut data = PlayerDataStore::new();
            data.entry("account:ada".into()).or_default().insert(
                "spellstorm".into(),
                SavedPlayerData {
                    data: serde_json::json!({ "level": revision }),
                    revision,
                },
            );
            Command::PlayerStoreSynced {
                settings: Default::default(),
                data,
            }
        };
        let fx = night.handle(synced(3));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::PlayerData { player_id, revision: 3, .. } if *player_id == ada
        )));
        // Older progress from a device that lagged behind changes nothing.
        let fx = night.handle(synced(2));
        assert!(!fx.iter().any(|e| matches!(e, Effect::PlayerData { .. })));
        assert_eq!(
            night
                .player_data(&GameId::new("spellstorm"), ada)
                .unwrap()
                .revision,
            3
        );
    }

    #[test]
    fn player_settings_are_per_player_and_follow_the_profile() {
        let mut night = GameNight::default();
        night.handle(join_cmd("Ada", Some(0), None));
        night.handle(join_cmd("Bo", Some(1), None));
        let (ada, bo) = (
            night.snapshot().players[0].id,
            night.snapshot().players[1].id,
        );
        let shooter = GameId::new("shooter");
        let fx = night.handle(Command::DeclareSettings {
            game: shooter.clone(),
            settings: vec![toggle("items", true), sensitivity()],
        });
        assert_eq!(player_values(&fx, ada), Some(&SettingValue::Number(100)));
        let snapshot = night.snapshot();
        assert!(!snapshot.settings[0].values.contains_key("sensitivity"));
        assert_eq!(
            snapshot.settings[0].players[&bo]["sensitivity"],
            SettingValue::Number(100)
        );

        // A party write cannot touch a player's knob, nor the reverse.
        let fx = night.handle(Command::SetSetting {
            game: Some(shooter.clone()),
            key: "sensitivity".into(),
            value: SettingValue::Number(150),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
        let fx = night.handle(Command::SetPlayerSetting {
            game: Some(shooter.clone()),
            player_id: ada,
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
        let fx = night.handle(Command::SetPlayerSetting {
            game: Some(shooter.clone()),
            player_id: ada,
            key: "sensitivity".into(),
            value: SettingValue::Number(999),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));

        // A guest's choice is theirs tonight only...
        let fx = night.handle(Command::SetPlayerSetting {
            game: Some(shooter.clone()),
            player_id: ada,
            key: "sensitivity".into(),
            value: SettingValue::Number(180),
        });
        assert_eq!(player_values(&fx, ada), Some(&SettingValue::Number(180)));
        assert!(!fx.iter().any(|e| matches!(e, Effect::PlayerSettingsStored)));
        assert_eq!(
            night.player_settings(&shooter, bo).unwrap()["sensitivity"],
            SettingValue::Number(100)
        );
        assert!(night.saved_player_settings().is_empty());

        // ...until they sign in: then it is saved with their profile.
        let fx = night.handle(Command::SetPlayerProfile {
            player_id: ada,
            profile: Some("account:ada".into()),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::PlayerSettingsStored)));
        assert_eq!(player_values(&fx, ada), Some(&SettingValue::Number(180)));
        let saved = night.saved_player_settings();
        assert_eq!(
            saved["account:ada"]["shooter"]["sensitivity"],
            SettingValue::Number(180)
        );

        // Another night: the profile's value comes back on a new player.
        let mut later = GameNight::default();
        later.load_player_settings(saved);
        later.handle(join_cmd("Ada", Some(0), None));
        let again = later.snapshot().players[0].id;
        later.handle(Command::DeclareSettings {
            game: shooter.clone(),
            settings: vec![sensitivity()],
        });
        assert_eq!(
            later.player_settings(&shooter, again).unwrap()["sensitivity"],
            SettingValue::Number(100)
        );
        let fx = later.handle(Command::SetPlayerProfile {
            player_id: again,
            profile: Some("account:ada".into()),
        });
        assert_eq!(player_values(&fx, again), Some(&SettingValue::Number(180)));
    }

    #[test]
    fn typed_batches_are_atomic_scoped_and_undoable() {
        use gamenight_protocol::SettingsAction;
        use std::collections::BTreeMap;
        let mut night = GameNight::default();
        night.handle(join_cmd("Player", Some(0), None));
        let player = night.snapshot().players[0].id;
        let g = GameId::new("g1");
        night.set_library(vec![meta("g1")]);
        night.handle(Command::GameConnected { game: g.clone() });
        night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![
                toggle("items", true),
                SettingSpec {
                    scope: Default::default(),
                    key: "arena".into(),
                    label: "Arena".into(),
                    description: None,
                    kind: SettingKind::Choice {
                        default: "earth".into(),
                        options: vec!["earth".into(), "moon".into()],
                    },
                },
            ],
        });
        let session = night.snapshot().warm_session.unwrap().id;
        let values = BTreeMap::from([
            ("items".into(), SettingValue::Toggle(false)),
            ("arena".into(), SettingValue::Choice("moon".into())),
        ]);
        let cmd = |revision, action, values| Command::ControlSettings {
            game: g.clone(),
            session,
            player_id: player,
            expected_revision: revision,
            action,
            values,
        };
        let original = night.snapshot().settings;
        let mut bad = values.clone();
        bad.insert("arena".into(), SettingValue::Choice("invented".into()));
        let fx = night.handle(cmd(0, SettingsAction::Set, bad));
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
        assert!(setting_pushed(&fx).is_none());
        assert_eq!(night.snapshot().settings, original);
        let fx = night.handle(cmd(0, SettingsAction::Set, values.clone()));
        assert_eq!(
            fx.iter()
                .filter(|e| matches!(e, Effect::SettingChanged { .. }))
                .count(),
            2
        );
        assert_eq!(night.snapshot().settings[0].revision, 1);
        assert_eq!(night.snapshot().settings[0].values, values);
        assert!(night
            .handle(cmd(0, SettingsAction::Set, values))
            .iter()
            .any(|e| matches!(e, Effect::Reject { .. })));
        night.handle(cmd(1, SettingsAction::Undo, BTreeMap::new()));
        assert_eq!(night.snapshot().settings[0].values, original[0].values);
        assert!(!night.snapshot().settings[0].can_undo);
        night.handle(Command::LeaveParty { player_id: player });
        assert!(night
            .handle(cmd(
                2,
                SettingsAction::Set,
                BTreeMap::from([("items".into(), SettingValue::Toggle(false))])
            ))
            .iter()
            .any(|e| matches!(e, Effect::Reject { .. })));
    }

    #[test]
    fn a_queued_game_is_set_up_before_it_loads() {
        use gamenight_protocol::{SessionId, SettingsAction};
        use std::collections::BTreeMap;
        let mut night = GameNight::default();
        night.handle(join_cmd("Player", Some(0), None));
        let player = night.snapshot().players[0].id;
        let (g1, g2) = (GameId::new("g1"), GameId::new("g2"));
        night.set_library(vec![meta("g1"), meta("g2")]);
        night.handle(Command::GameConnected { game: g1.clone() });
        night.handle(Command::DeclareSettings {
            game: g1.clone(),
            settings: vec![toggle("items", true)],
        });
        let warm = night.snapshot().warm_session.unwrap().id;
        // g2 declared on an earlier night; tonight it has not loaded yet.
        night.load_known_settings(vec![
            (g2.clone(), vec![toggle("items", true)]),
            (g1.clone(), vec![toggle("ignored", true)]),
        ]);
        let snap = night.snapshot();
        assert_eq!(snap.settings.len(), 2);
        assert!(snap
            .settings
            .iter()
            .any(|s| s.game == g1 && s.values.contains_key("items")));
        let off = BTreeMap::from([("items".into(), SettingValue::Toggle(false))]);
        let cmd = |game: &GameId, session, revision| Command::ControlSettings {
            game: game.clone(),
            session,
            player_id: player,
            expected_revision: revision,
            action: SettingsAction::Set,
            values: off.clone(),
        };
        // A loaded game is changed against its own session only.
        assert!(night
            .handle(cmd(&g1, SessionId::waiting(), 0))
            .iter()
            .any(|e| matches!(e, Effect::Reject { .. })));
        // One that is not loaded, against the waiting session only.
        assert!(night
            .handle(cmd(&g2, warm, 0))
            .iter()
            .any(|e| matches!(e, Effect::Reject { .. })));
        let fx = night.handle(cmd(&g2, SessionId::waiting(), 0));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::SettingsAccepted { session, revision: 1, .. } if *session == SessionId::waiting()
        )));
        // When g2 loads and declares again, it gets the value chosen for it.
        night.handle(Command::GameConnected { game: g2.clone() });
        let fx = night.handle(Command::DeclareSettings {
            game: g2.clone(),
            settings: vec![toggle("items", true)],
        });
        assert_eq!(
            setting_pushed(&fx),
            Some((&g2, "items", &SettingValue::Toggle(false)))
        );
    }

    #[test]
    fn settings_declare_set_and_validate() {
        let mut night = GameNight::default();
        let g = GameId::new("g1");
        let fx = night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![
                toggle("items", true),
                SettingSpec {
                    scope: Default::default(),
                    key: "stock".into(),
                    label: "Stock".into(),
                    description: None,
                    kind: SettingKind::Number {
                        default: 3,
                        min: 1,
                        max: 99,
                    },
                },
            ],
        });
        // Defaults only: nothing to push to the game yet.
        assert!(setting_pushed(&fx).is_none());
        let snap = night.snapshot();
        assert_eq!(snap.settings.len(), 1);
        assert_eq!(snap.settings[0].values["items"], SettingValue::Toggle(true));

        // A valid write lands in the snapshot and is pushed to the game.
        let fx = night.handle(Command::SetSetting {
            game: Some(g.clone()),
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });
        let (game, key, value) = setting_pushed(&fx).unwrap();
        assert_eq!(
            (game, key, value),
            (&g, "items", &SettingValue::Toggle(false))
        );
        assert_eq!(
            night.snapshot().settings[0].values["items"],
            SettingValue::Toggle(false)
        );

        // Unknown keys are named-and-listed; bad values state the rule.
        let fx = night.handle(Command::SetSetting {
            game: Some(g.clone()),
            key: "itemz".into(),
            value: SettingValue::Toggle(true),
        });
        assert!(matches!(&fx[0], Effect::Reject { reason }
            if reason.contains("no setting 'itemz'") && reason.contains("items, stock")));
        let fx = night.handle(Command::SetSetting {
            game: Some(g.clone()),
            key: "stock".into(),
            value: SettingValue::Number(500),
        });
        assert!(matches!(&fx[0], Effect::Reject { reason }
            if reason.contains("between 1 and 99")));

        // Writing the current value again changes nothing → no push.
        let fx = night.handle(Command::SetSetting {
            game: Some(g),
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });
        assert!(setting_pushed(&fx).is_none());
    }

    #[test]
    fn set_setting_defaults_to_the_active_game() {
        let mut night = GameNight::default();
        let fx = night.handle(Command::SetSetting {
            game: None,
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });
        assert!(matches!(&fx[0], Effect::Reject { reason }
            if reason.contains("nothing is playing")));

        night.handle(Command::GameConnected {
            game: GameId::new("g1"),
        });
        night.handle(Command::DeclareSettings {
            game: GameId::new("g1"),
            settings: vec![toggle("items", true)],
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("g1")],
        });
        let (_, s1) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: s1 });

        // g1 is live: "disable items" needs no game id.
        let fx = night.handle(Command::SetSetting {
            game: None,
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });
        assert!(setting_pushed(&fx).is_some());
    }

    #[test]
    fn changed_values_survive_reconnect_and_redeclare() {
        let mut night = GameNight::default();
        let g = GameId::new("g1");
        night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![toggle("items", true)],
        });
        night.handle(Command::SetSetting {
            game: Some(g.clone()),
            key: "items".into(),
            value: SettingValue::Toggle(false),
        });

        // The process crashes and comes back: values survive, and the
        // re-declaration replays every non-default value to the game.
        night.handle(Command::GameDisconnected { game: g.clone() });
        assert_eq!(
            night.snapshot().settings[0].values["items"],
            SettingValue::Toggle(false)
        );
        let fx = night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![toggle("items", true), toggle("teams", false)],
        });
        let (_, key, value) = setting_pushed(&fx).unwrap();
        assert_eq!((key, value), ("items", &SettingValue::Toggle(false)));
        // The new knob starts at its default.
        assert_eq!(
            night.snapshot().settings[0].values["teams"],
            SettingValue::Toggle(false)
        );
    }

    #[test]
    fn a_changed_default_reaches_a_party_that_never_chose() {
        // Frog Fighter moved its defaults; a party still holding the old
        // default kept getting it, as if somebody had chosen it.
        let mut night = GameNight::default();
        let g = GameId::new("g1");
        night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![toggle("items", true), toggle("teams", false)],
        });
        night.handle(Command::SetSetting {
            game: Some(g.clone()),
            key: "teams".into(),
            value: SettingValue::Toggle(true),
        });
        night.handle(Command::GameDisconnected { game: g.clone() });
        let fx = night.handle(Command::DeclareSettings {
            game: g.clone(),
            settings: vec![toggle("items", false), toggle("teams", false)],
        });
        let values = &night.snapshot().settings[0].values;
        assert_eq!(values["items"], SettingValue::Toggle(false), "new default");
        assert_eq!(
            values["teams"],
            SettingValue::Toggle(true),
            "real choice kept"
        );
        let (_, key, _) = setting_pushed(&fx).unwrap();
        assert_eq!(key, "teams");
    }

    #[test]
    fn malformed_declarations_are_rejected() {
        let mut night = GameNight::default();
        let fx = night.handle(Command::DeclareSettings {
            game: GameId::new("g1"),
            settings: vec![toggle("items", true), toggle("items", false)],
        });
        assert!(matches!(&fx[0], Effect::Reject { reason }
            if reason.contains("duplicate setting key 'items'")));

        let fx = night.handle(Command::DeclareSettings {
            game: GameId::new("g1"),
            settings: vec![SettingSpec {
                scope: Default::default(),
                key: "arena".into(),
                label: "Arena".into(),
                description: None,
                kind: SettingKind::Choice {
                    default: "moon".into(),
                    options: vec!["meadow".into()],
                },
            }],
        });
        assert!(matches!(&fx[0], Effect::Reject { reason }
            if reason.contains("illegal default")));
        assert!(night.snapshot().settings.is_empty());
    }

    /// A persistent lobby sits in the shelf right alongside the
    /// games it launches into — it has to, since the shelf is also where
    /// its own launch spec lives. Rotation must still skip straight past it.
    #[test]
    fn warm_never_targets_the_lobby_game() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });

        let (game, _) = prepared_session(&fx).expect("towerfall warms");
        assert_eq!(game, GameId::new("towerfall"));
        assert!(night.snapshot().warm_session.is_some());
    }

    #[test]
    fn autoplay_warms_past_a_game_the_host_holds() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        let launchable = |id: &str| {
            let mut game = meta(id);
            game.launch = Some(gamenight_protocol::LaunchSpec {
                command: format!("{id}-game"),
                args: vec![],
                cwd: None,
                env: Default::default(),
            });
            game
        };
        night.set_library(vec![
            meta("lobby"),
            launchable("first"),
            launchable("second"),
        ]);
        let launched = |fx: &[Effect]| {
            fx.iter()
                .filter_map(|e| match e {
                    Effect::Launch { game } => Some(game.0.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let first = launched(&night.ensure_warm());
        assert_eq!(first.len(), 1);
        let held = GameId::new(&first[0]);
        // The host refuses to start it again (it crashed): warm the other one.
        let fx = night.set_held_games([held.clone()].into_iter().collect());
        let other = launched(&fx);
        assert_eq!(other.len(), 1, "another game warms");
        assert_ne!(other[0], held.0);
        assert_eq!(
            night.snapshot().warming.map(|e| e.game.0),
            Some(other[0].clone()),
            "the lobby shows the game that is really loading"
        );
        // A player's pick of the held game still asks for it.
        night.handle(Command::QueueNext { game: held.clone() });
        assert_eq!(night.snapshot().warming.map(|e| e.game), Some(held));
    }

    #[test]
    fn startup_preloads_the_first_game_before_play_next() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        let mut game = meta("first");
        game.launch = Some(gamenight_protocol::LaunchSpec {
            command: "first-game".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
        });
        night.set_library(vec![meta("lobby"), game]);
        let fx = night.ensure_warm();
        assert!(fx.iter().any(
            |effect| matches!(effect, Effect::Launch { game } if game == &GameId::new("first"))
        ));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("first"),
        });
        let (_, session) = prepared_session(&fx).expect("first game prepares without Play Next");
        let fx = night.handle(Command::SessionReady { session });
        assert!(
            started_session(&fx).is_none(),
            "preloading must not take the screen"
        );
        assert_eq!(
            night.snapshot().warm_session.unwrap().phase,
            SessionPhase::Ready
        );
        let fx = night.handle(Command::Next);
        assert_eq!(
            started_session(&fx),
            Some(session),
            "Play Next uses the already prepared session"
        );
    }

    /// With no lobby, the very first ready game auto-starts (see
    /// `full_night_flow`). With one, nothing has ever been `active` for as
    /// long as the lobby's running — that must not be mistaken for "the
    /// night hasn't started yet" and auto-launch the first warm game out
    /// from under whoever's still deciding in the lobby.
    #[test]
    fn ready_first_game_does_not_autostart_over_a_lobby() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");

        let fx = night.handle(Command::SessionReady { session: warm });
        assert_eq!(started_session(&fx), None);
        assert!(night.snapshot().active_session.is_none());

        // An explicit Next actually starts it.
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(warm));
    }

    /// A game that drops out mid-run (crash, quit, lost socket) sends the
    /// couch back to the lobby; the next game waits for someone to pick it.
    #[test]
    fn a_game_dropping_out_over_a_lobby_never_starts_the_next_one() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("spellstorm"), meta("neon-trails")]);
        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("spellstorm"),
        });
        night.handle(Command::GameConnected {
            game: GameId::new("neon-trails"),
        });
        let fx = night.handle(Command::SetPlaylist {
            entries: vec![entry("spellstorm"), entry("neon-trails")],
        });
        let (_, first) = prepared_session(&fx).expect("spellstorm warms");
        night.handle(Command::SessionReady { session: first });
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(first));
        let warm = night.snapshot().warm_session;
        if let Some(w) = warm {
            night.handle(Command::SessionReady { session: w.id });
        }

        let fx = night.handle(Command::GameDisconnected {
            game: GameId::new("spellstorm"),
        });
        assert_eq!(started_session(&fx), None, "nobody chose the next game");
        assert!(night.snapshot().active_session.is_none());
        assert_eq!(
            lobby_focus(&fx),
            Some(true),
            "the lobby takes the screen back"
        );
        // Picking it in the lobby still works.
        let fx = night.handle(Command::Next);
        assert!(started_session(&fx).is_some());
    }

    fn lobby_focus(fx: &[Effect]) -> Option<bool> {
        fx.iter().find_map(|e| match e {
            Effect::LobbyFocus { active, .. } => Some(*active),
            _ => None,
        })
    }

    /// The lobby needs to know when to mute itself and step out of the way
    /// (some other game just took over), and when to reclaim the screen
    /// (that game's gone and nothing replaced it) — exactly once per actual
    /// change, not spammed on every unrelated command.
    #[test]
    fn lobby_focus_follows_whether_anything_else_is_active() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        // The lobby connecting is always told where it stands — it has no way
        // to know (see `a_freshly_connected_lobby_is_told_whether_it_has_the
        // _screen`). Nothing else is running, so: the screen is yours.
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        assert_eq!(lobby_focus(&fx), Some(true));

        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");
        // Warming isn't playing yet — the lobby still has the room.
        assert_eq!(lobby_focus(&fx), None);

        // Ready + an explicit Next actually starts towerfall — now the lobby
        // yields.
        night.handle(Command::SessionReady { session: warm });
        let fx = night.handle(Command::Next);
        assert_eq!(started_session(&fx), Some(warm));
        assert_eq!(lobby_focus(&fx), Some(false));

        // Repeating a no-op command doesn't re-fire it.
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        assert_eq!(lobby_focus(&fx), None);

        // towerfall crashes with nothing warm to replace it — the lobby
        // reclaims focus.
        let fx = night.handle(Command::GameDisconnected {
            game: GameId::new("towerfall"),
        });
        assert_eq!(lobby_focus(&fx), Some(true));
    }

    /// A warming game may report how far along it is, so the lobby's screen
    /// can show the party something that moves. Optional, clamped, and only
    /// ever about the session that's actually still loading.
    #[test]
    fn a_warming_game_can_report_its_loading_progress() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");

        // Nothing reported yet: no invented number.
        assert_eq!(night.snapshot().warm_session.unwrap().progress, None);

        night.handle(Command::SessionProgress {
            session: warm,
            percent: 40,
            label: Some("loading the arena".into()),
        });
        let info = night.snapshot().warm_session.unwrap();
        assert_eq!(info.progress, Some(40));
        assert_eq!(info.progress_label.as_deref(), Some("loading the arena"));

        // A game that overshoots doesn't get to put 250% on the TV.
        night.handle(Command::SessionProgress {
            session: warm,
            percent: 250,
            label: None,
        });
        assert_eq!(night.snapshot().warm_session.unwrap().progress, Some(100));

        // Repeating the same value changes nothing, so screens aren't woken
        // for a report that says what they already show.
        let fx = night.handle(Command::SessionProgress {
            session: warm,
            percent: 100,
            label: None,
        });
        assert!(
            fx.is_empty(),
            "unchanged progress should produce no effects"
        );

        // Progress for a session that isn't the warm one is a normal race
        // (it just started, or was disposed), not an error to surface.
        let fx = night.handle(Command::SessionProgress {
            session: gamenight_protocol::SessionId::new(),
            percent: 10,
            label: None,
        });
        assert!(fx.is_empty());
    }

    /// A game downloading in the background is visible to every screen before
    /// it is playable, so the party can watch it arrive instead of staring at
    /// a shelf that silently grows.
    #[test]
    fn install_progress_reaches_the_snapshot() {
        let mut night = GameNight::default();

        let status = |state, percent| gamenight_protocol::InstallStatus {
            game: GameId::new("growing-guns"),
            title: "Growing Guns".into(),
            state,
            percent,
            label: None,
        };

        let fx = night.handle(Command::InstallProgress {
            status: status(gamenight_protocol::InstallState::Downloading, Some(30)),
        });
        assert!(fx.contains(&Effect::StateChanged));
        let installs = night.snapshot().installs;
        assert_eq!(installs.len(), 1);
        assert_eq!(installs[0].percent, Some(30));

        // The same report twice doesn't wake every screen in the house.
        let fx = night.handle(Command::InstallProgress {
            status: status(gamenight_protocol::InstallState::Downloading, Some(30)),
        });
        assert!(
            fx.is_empty(),
            "an unchanged report should produce no effects"
        );

        // One entry per game, updated in place — not a growing log.
        night.handle(Command::InstallProgress {
            status: status(gamenight_protocol::InstallState::Downloading, Some(70)),
        });
        let installs = night.snapshot().installs;
        assert_eq!(installs.len(), 1);
        assert_eq!(installs[0].percent, Some(70));

        // An installer that overshoots doesn't get to put 250% on the TV.
        night.handle(Command::InstallProgress {
            status: status(gamenight_protocol::InstallState::Downloading, Some(250)),
        });
        assert_eq!(night.snapshot().installs[0].percent, Some(100));
    }

    /// The host's music reaches every screen, and only says so when it
    /// actually changed — the watcher polls far more often than a track
    /// changes, and each broadcast is a whole party snapshot.
    #[test]
    fn now_playing_reaches_the_snapshot_only_when_it_changes() {
        let mut night = GameNight::default();
        let track = |title: &str, playing| gamenight_protocol::NowPlaying {
            title: title.into(),
            artist: "Gabriel Fauré".into(),
            playing,
            source: "Spotify".into(),
        };

        // Nothing on: nothing to render, and nothing said about it.
        assert!(night.snapshot().now_playing.is_none());
        assert!(night.handle(Command::NowPlaying { track: None }).is_empty());

        let fx = night.handle(Command::NowPlaying {
            track: Some(track("In Paradisum", true)),
        });
        assert!(fx.contains(&Effect::StateChanged));
        assert_eq!(
            night.snapshot().now_playing.map(|t| t.title),
            Some("In Paradisum".to_string())
        );

        let fx = night.handle(Command::NowPlaying {
            track: Some(track("In Paradisum", true)),
        });
        assert!(fx.is_empty(), "the same track again should wake nobody");

        // The music stopping is a change like any other.
        let fx = night.handle(Command::NowPlaying { track: None });
        assert!(fx.contains(&Effect::StateChanged));
        assert!(night.snapshot().now_playing.is_none());
    }

    #[test]
    fn the_crossfade_only_moves_on_a_host_that_can() {
        let mut night = GameNight::default();
        assert!(night
            .handle(Command::SetGameVolume { volume: 40 })
            .is_empty());
        assert_eq!(night.snapshot().game_volume, None);
        night.load_game_volume(100);
        assert_eq!(
            night.handle(Command::SetGameVolume { volume: 40 }),
            vec![Effect::GameVolume { volume: 40 }, Effect::StateChanged]
        );
        assert!(night
            .handle(Command::SetGameVolume { volume: 40 })
            .is_empty());
        assert_eq!(night.snapshot().game_volume, Some(40));
    }

    /// A pad press goes out to the host machine — and play/pause flips what
    /// the lobby shows immediately, rather than waiting a poll to admit
    /// anything happened.
    #[test]
    fn a_pad_press_controls_the_hosts_music() {
        let mut night = GameNight::default();
        use gamenight_protocol::MediaAction;

        // Nothing playing: nothing to control, and no complaint about it.
        assert!(night
            .handle(Command::MediaControl {
                action: MediaAction::PlayPause,
            })
            .is_empty());
        // Except Resume: that's how the jukebox puts music on to begin with.
        assert_eq!(
            night.handle(Command::MediaControl {
                action: MediaAction::Resume,
            }),
            vec![Effect::MediaControl {
                action: MediaAction::Resume
            }]
        );

        night.handle(Command::NowPlaying {
            track: Some(gamenight_protocol::NowPlaying {
                title: "In Paradisum".into(),
                artist: "Gabriel Fauré".into(),
                playing: true,
                source: "Spotify".into(),
            }),
        });

        let fx = night.handle(Command::MediaControl {
            action: MediaAction::PlayPause,
        });
        assert!(fx.contains(&Effect::MediaControl {
            action: MediaAction::PlayPause
        }));
        assert!(fx.contains(&Effect::StateChanged));
        assert_eq!(night.snapshot().now_playing.map(|t| t.playing), Some(false));

        // A skip is sent on, but the title stays whatever the host's player
        // last said it was — inventing the next one would only be wrong.
        let fx = night.handle(Command::MediaControl {
            action: MediaAction::NextTrack,
        });
        assert_eq!(
            fx,
            vec![Effect::MediaControl {
                action: MediaAction::NextTrack
            }]
        );
        assert_eq!(
            night.snapshot().now_playing.map(|t| t.title),
            Some("In Paradisum".to_string())
        );
    }

    /// Whatever is actually moving leads the list, so a screen that shows one
    /// line shows the right one without knowing the ordering rules.
    #[test]
    fn installs_are_ordered_by_what_is_actually_happening() {
        let mut night = GameNight::default();
        let status = |id: &str, state| gamenight_protocol::InstallStatus {
            game: GameId::new(id),
            title: id.to_uppercase(),
            state,
            percent: None,
            label: None,
        };
        use gamenight_protocol::InstallState::*;

        for (id, state) in [
            ("done", Installed),
            ("queued", Queued),
            ("broken", Failed),
            ("moving", Downloading),
        ] {
            night.handle(Command::InstallProgress {
                status: status(id, state),
            });
        }

        let order: Vec<_> = night
            .snapshot()
            .installs
            .iter()
            .map(|i| i.game.0.clone())
            .collect();
        assert_eq!(order, vec!["moving", "queued", "done", "broken"]);
    }

    /// The payoff for all the progress plumbing: when the download lands, the
    /// game is playable *now*. Without this the party watches a bar reach
    /// 100% and then has nothing to press until the daemon restarts.
    #[test]
    fn a_finished_install_joins_the_shelf_and_the_playlist() {
        let mut night = GameNight::default();
        night.set_library(vec![meta("lobby")]);

        let mut growing_guns = meta("growing-guns");
        growing_guns.launch = Some(gamenight_protocol::LaunchSpec {
            command: "/games/growing-guns".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
        });
        let fx = night.add_to_library(growing_guns.clone());
        assert!(fx.contains(&Effect::StateChanged));

        let snap = night.snapshot();
        assert!(snap
            .library
            .iter()
            .any(|m| m.id == GameId::new("growing-guns")));
        assert!(
            snap.playlist
                .entries
                .iter()
                .any(|e| e.game == GameId::new("growing-guns")),
            "a game nobody can queue is not really on the shelf"
        );

        // A re-install must not produce the game twice.
        night.add_to_library(growing_guns);
        let snap = night.snapshot();
        assert_eq!(snap.library.len(), 2);
        let queued = |id: &str| {
            snap.playlist
                .entries
                .iter()
                .filter(|e| e.game == GameId::new(id))
                .count()
        };
        assert_eq!(queued("growing-guns"), 1);
    }

    /// Calling up the party overlay mid-match is the way back to the lobby:
    /// the game pauses and the lobby takes the screen, and closing the
    /// overlay hands both back. Without this the only exit from a running
    /// game is ending it.
    #[test]
    fn the_overlay_hands_the_screen_back_to_the_lobby_and_returns_it() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");
        night.handle(Command::SessionReady { session: warm });
        let fx = night.handle(Command::Next);
        assert_eq!(lobby_focus(&fx), Some(false), "towerfall took the screen");

        // Overlay up: towerfall pauses and the lobby is what to look at.
        let fx = night.handle(Command::OverlayOpened);
        assert_eq!(lobby_focus(&fx), Some(true));
        assert_eq!(
            night.snapshot().active_session.map(|s| s.phase),
            Some(SessionPhase::Paused),
        );

        // Overlay away: towerfall resumes and takes the screen back.
        let fx = night.handle(Command::OverlayClosed);
        assert_eq!(lobby_focus(&fx), Some(false));
        assert_eq!(
            night.snapshot().active_session.map(|s| s.phase),
            Some(SessionPhase::Running),
        );
    }

    /// Cmd+Tab is a "go".
    ///
    /// The party can always reach for a window, and the window server has the
    /// final say over who gets the screen — so reaching for a game is the
    /// clearest statement of intent there is. A warm game switched to starts;
    /// a paused game switched to resumes; a game with nothing ready to play
    /// does nothing at all, because a stray focus event must never be able to
    /// change the night's plan.
    #[test]
    fn reaching_for_a_games_window_is_a_go_signal() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");

        // Still loading: reaching for it can't start what isn't ready, and it
        // must not quietly rearrange the night either.
        let fx = night.handle(Command::RequestStart {
            game: GameId::new("towerfall"),
        });
        assert_eq!(started_session(&fx), None);
        assert_eq!(night.snapshot().active_session, None);

        // Ready and warm: switching to its window is the party asking to play.
        night.handle(Command::SessionReady { session: warm });
        let fx = night.handle(Command::RequestStart {
            game: GameId::new("towerfall"),
        });
        assert_eq!(started_session(&fx), Some(warm));
        assert_eq!(lobby_focus(&fx), Some(false), "the lobby steps back");

        // Out to the party, then back to the game's window: that's "back in".
        night.handle(Command::OverlayOpened);
        assert_eq!(
            night.snapshot().active_session.map(|s| s.phase),
            Some(SessionPhase::Paused),
        );
        let fx = night.handle(Command::RequestStart {
            game: GameId::new("towerfall"),
        });
        assert_eq!(
            night.snapshot().active_session.map(|s| s.phase),
            Some(SessionPhase::Running),
        );
        assert_eq!(lobby_focus(&fx), Some(false));

        // A game nobody warmed, whose window happened to get focus: nothing.
        let before = night.snapshot();
        let fx = night.handle(Command::RequestStart {
            game: GameId::new("some-other-game"),
        });
        assert!(fx.is_empty());
        assert_eq!(night.snapshot().active_session, before.active_session);
    }

    /// An explicitly paused night stays paused: reaching for the game's window
    /// is not a licence to undo a pause the party asked for by hand.
    #[test]
    fn reaching_for_a_deliberately_paused_game_leaves_it_paused() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");
        night.handle(Command::SessionReady { session: warm });
        night.handle(Command::Next);

        night.handle(Command::Pause);
        night.handle(Command::RequestStart {
            game: GameId::new("towerfall"),
        });
        assert_eq!(
            night.snapshot().active_session.map(|s| s.phase),
            Some(SessionPhase::Paused),
            "only the party un-pauses what the party paused",
        );
    }

    /// A lobby process that has just connected is told where it stands, both
    /// ways round. It cannot know: it comes up as the daemon's background
    /// child, which is not the same as having the couch's attention — and if
    /// it restarted mid-match, coming up "focused by default" would put it on
    /// top of the game the party is playing.
    #[test]
    fn a_freshly_connected_lobby_is_told_whether_it_has_the_screen() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("lobby"), meta("towerfall")]);

        // Nothing playing: the lobby is what the couch should be looking at,
        // and nobody else is going to bring it forward.
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        assert_eq!(lobby_focus(&fx), Some(true));

        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");
        night.handle(Command::SessionReady { session: warm });
        night.handle(Command::Next);

        // The lobby crashed and came back mid-match: it does not get the
        // screen just because it is new.
        night.handle(Command::GameDisconnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        assert_eq!(lobby_focus(&fx), Some(false));
    }

    /// The game that's playing is not a game that's loading. On a shelf of
    /// one playable title, rotation's next target is the title already on
    /// screen — and `maybe_warm` won't touch it, since one process hosts one
    /// session. Reporting it as `warming` anyway left the lobby's TV stuck on
    /// "LOADING… <the game you are currently playing>" for the whole match.
    #[test]
    fn the_game_thats_playing_is_never_reported_as_warming() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![meta("towerfall"), meta("lobby")]);

        night.handle(Command::GameConnected {
            game: GameId::new("lobby"),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("towerfall"),
        });
        let (_, warm) = prepared_session(&fx).expect("towerfall warms");

        // Still warming: that's a truthful "loading".
        assert_eq!(
            night.snapshot().warming.map(|e| e.game),
            None,
            "a warm session reports through warm_session, not warming"
        );
        night.handle(Command::SessionReady { session: warm });
        night.handle(Command::Next);

        // Now it's the active game, and the only other shelf entry is the
        // lobby — so there is nothing left to warm and nothing to claim is.
        let snapshot = night.snapshot();
        assert_eq!(
            snapshot.active_session.map(|s| s.game),
            Some(GameId::new("towerfall"))
        );
        assert_eq!(snapshot.warm_session, None);
        assert_eq!(snapshot.warming, None, "the running game is not loading");
    }
}

#[cfg(test)]
mod player_count_fit_tests {
    use super::night::*;
    use gamenight_protocol::*;

    /// Session ids the effects say to dispose.
    fn disposed_sessions(fx: &[Effect]) -> Vec<SessionId> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::ToGame {
                    session,
                    command: GameCommand::Dispose,
                    ..
                } => Some(*session),
                _ => None,
            })
            .collect()
    }

    /// The game and session of the single `Prepare` effect, if present.
    fn prepared_session(fx: &[Effect]) -> Option<(GameId, SessionId)> {
        fx.iter().find_map(|e| match e {
            Effect::ToGame {
                game,
                session,
                command: GameCommand::Prepare { .. },
            } => Some((game.clone(), *session)),
            _ => None,
        })
    }

    /// The seats carried by the single `Prepare` effect, if present.
    fn prepared_seats(fx: &[Effect]) -> Option<Vec<Seat>> {
        fx.iter().find_map(|e| match e {
            Effect::ToGame {
                command: GameCommand::Prepare { seats, .. },
                ..
            } => Some(seats.clone()),
            _ => None,
        })
    }

    fn game(id: &str, min: u8, max: u8, best: Option<u8>) -> GameMeta {
        GameMeta {
            id: GameId::new(id),
            title: id.into(),
            beta: false,
            version: None,
            tagline: None,
            cover: None,
            icon: None,
            screenshot: None,
            live_screenshot: None,
            color: None,
            emoji: None,
            players: None,
            min_players: Some(min),
            max_players: Some(max),
            best_players: best,
            play_with: Default::default(),
            min_phones: None,
            launch: Some(LaunchSpec {
                command: "/bin/true".into(),
                args: vec![],
                cwd: None,
                env: Default::default(),
            }),
        }
    }

    fn join(name: &str) -> Command {
        Command::JoinParty {
            name: name.into(),
            seat: None,
            color: None,
            avatar: None,
            library: vec![],
        }
    }

    /// A game whose range excludes the party must not be warmed.
    #[test]
    fn warms_a_game_that_fits_the_party() {
        let mut night = GameNight::default();
        // "four-only" is first in rotation, so only fit-filtering can keep it
        // from being chosen.
        night.set_library(vec![game("four-only", 4, 4, None), game("duo", 2, 2, None)]);
        night.handle(join("a"));
        night.handle(join("b"));
        night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });

        let warm = night.snapshot().warm_session.map(|s| s.game);
        assert_eq!(
            warm,
            Some(GameId::new("duo")),
            "two players must not be handed a four-player-only game"
        );
    }

    /// The promise is that the next game is always warm *and correct*. Gaining
    /// a player must swap a game that no longer fits.
    #[test]
    fn a_new_seat_rewarms_when_the_game_stops_fitting() {
        let mut night = GameNight::default();
        night.set_library(vec![game("duo", 2, 2, None), game("quad", 3, 4, None)]);
        night.handle(join("a"));
        night.handle(join("b"));
        night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });
        assert_eq!(
            night.snapshot().warm_session.map(|s| s.game),
            Some(GameId::new("duo")),
            "two players start on the two-player game"
        );

        // A third person sits down: "duo" is now wrong.
        night.handle(join("c"));
        night.handle(Command::GameConnected {
            game: GameId::new("quad"),
        });
        assert_eq!(
            night.snapshot().warm_session.map(|s| s.game),
            Some(GameId::new("quad")),
            "a third player must swap the warm game for one that fits"
        );
    }

    /// …and shrinking counts too.
    #[test]
    fn leaving_rewarms_when_the_game_stops_fitting() {
        let mut night = GameNight::default();
        night.set_library(vec![game("quad", 3, 4, None), game("duo", 1, 2, None)]);
        for n in ["a", "b", "c"] {
            night.handle(join(n));
        }
        night.handle(Command::GameConnected {
            game: GameId::new("quad"),
        });
        assert_eq!(
            night.snapshot().warm_session.map(|s| s.game),
            Some(GameId::new("quad"))
        );

        let leaver = night.snapshot().players[0].id;
        night.handle(Command::LeaveParty { player_id: leaver });
        night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });
        assert_eq!(
            night.snapshot().warm_session.map(|s| s.game),
            Some(GameId::new("duo")),
            "dropping to two players must swap off the 3-4 player game"
        );
    }

    /// A game that still fits keeps its slot — but not its session: it was
    /// prepared for a party of one and there are two people now. `prepare`
    /// is the only time a game is told who is playing, so the seating change
    /// has to arrive as a fresh session or it never arrives at all.
    #[test]
    fn a_join_rewarms_a_still_fitting_game_for_the_new_seating() {
        let mut night = GameNight::default();
        night.set_library(vec![game("wide", 1, 4, None), game("other", 1, 4, None)]);
        night.handle(join("a"));
        night.handle(Command::GameConnected {
            game: GameId::new("wide"),
        });
        let before = night.snapshot().warm_session.map(|s| s.id);
        assert!(before.is_some());

        let fx = night.handle(join("b"));
        assert_eq!(
            disposed_sessions(&fx),
            before.into_iter().collect::<Vec<_>>()
        );
        let (game_id, after) = prepared_session(&fx).expect("warms again for two");
        assert_eq!(game_id, GameId::new("wide"), "same game, new session");
        assert_ne!(Some(after), before);
        let seats = prepared_seats(&fx).expect("prepare carries the new seating");
        assert_eq!(
            seats.iter().filter(|s| !s.occupant.is_empty()).count(),
            2,
            "the second player must be in the seats the game is given"
        );
    }

    #[test]
    fn late_ready_after_seat_change_does_not_reject_or_start_the_new_session() {
        let mut night = GameNight::default();
        night.set_library(vec![game("wide", 1, 4, None)]);
        night.handle(join("a"));
        night.handle(Command::GameConnected {
            game: GameId::new("wide"),
        });
        let old = night.snapshot().warm_session.unwrap().id;
        let effects = night.handle(join("b"));
        let (_, new) = prepared_session(&effects).unwrap();
        assert_ne!(old, new);
        let late = night.handle(Command::SessionReady { session: old });
        assert!(!late
            .iter()
            .any(|effect| matches!(effect, Effect::Reject { .. })));
        assert!(!late.iter().any(|effect| matches!(
            effect,
            Effect::ToGame {
                command: GameCommand::Start,
                ..
            }
        )));
        assert_eq!(
            night.snapshot().warm_session.unwrap().phase,
            SessionPhase::Preparing
        );
        let ready = night.handle(Command::SessionReady { session: new });
        assert!(ready.iter().any(|effect| matches!(effect, Effect::ToGame { session, command: GameCommand::Start, .. } if *session == new)));
        // An invented session is still a protocol error.
        let unknown = night.handle(Command::SessionReady {
            session: SessionId::new(),
        });
        assert!(unknown
            .iter()
            .any(|effect| matches!(effect, Effect::Reject { .. })));
    }

    #[test]
    fn preferred_colours_respect_join_order_not_update_or_seat_order() {
        let mut night = GameNight::default();
        night.handle(join("first"));
        night.handle(join("second"));
        let a = night.snapshot().players[0].id;
        let b = night.snapshot().players[1].id;
        night.handle(Command::SetPlayerColor {
            player_id: b,
            color: "#55A0FF".into(),
        });
        night.handle(Command::SetPlayerColor {
            player_id: a,
            color: "#55a0ff".into(),
        });
        let players = night.snapshot().players;
        assert_eq!(players[0].color.as_deref(), Some("#55a0ff"));
        assert_ne!(players[1].color, players[0].color);
        night.handle(Command::SetPlayerColor {
            player_id: b,
            color: "#55a0ff".into(),
        });
        assert_eq!(
            night.snapshot().players[0].color.as_deref(),
            Some("#55a0ff")
        );
        night.handle(Command::LeaveParty { player_id: a });
        assert_eq!(
            night.snapshot().players[0].color.as_deref(),
            Some("#55a0ff")
        );
    }

    #[test]
    fn skin_preference_survives_game_colour_changes() {
        let mut night = GameNight::default();
        night.handle(join("Ada"));
        let id = night.snapshot().players[0].id;
        night.handle(Command::SetPlayerSkinColor {
            player_id: id,
            skin_color: "#925c3b".into(),
        });
        night.handle(Command::SetPlayerColor {
            player_id: id,
            color: "#ff0000".into(),
        });
        let player = &night.snapshot().players[0];
        assert_eq!(player.skin_color.as_deref(), Some("#925c3b"));
        assert_eq!(player.color.as_deref(), Some("#ff0000"));
        let fx = night.handle(Command::SetPlayerSkinColor {
            player_id: id,
            skin_color: "invalid".into(),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
        assert_eq!(
            night.snapshot().players[0].skin_color.as_deref(),
            Some("#925c3b")
        );
    }

    /// A changed name reaches the warm game without preparing it again.
    #[test]
    fn a_rename_refreshes_the_warm_profile() {
        let mut night = GameNight::default();
        night.set_library(vec![game("wide", 1, 4, None)]);
        night.handle(join("a"));
        night.handle(Command::GameConnected {
            game: GameId::new("wide"),
        });
        let before = night.snapshot().warm_session.map(|s| s.id);
        assert!(before.is_some());

        let player_id = night.snapshot().players[0].id;
        let fx = night.handle(Command::RenamePlayer {
            player_id,
            name: "Ada".into(),
        });
        assert_eq!(night.snapshot().warm_session.map(|s| s.id), before);
        assert!(fx.iter().any(|e| matches!(e, Effect::ToGame { command: GameCommand::PlayersUpdated { players }, .. } if players.iter().any(|p| p.name == "Ada"))));
        assert!(!fx.iter().any(|e| matches!(
            e,
            Effect::ToGame {
                command: GameCommand::Prepare { .. },
                ..
            }
        )));
    }

    /// Games recognise a profile between nights by its per-game key, never by
    /// the party's player id; overlays never see it.
    #[test]
    fn a_profile_gives_games_a_per_game_key() {
        let mut night = GameNight::default();
        night.set_library(vec![game("wide", 1, 4, None)]);
        night.handle(join("a"));
        night.handle(Command::GameConnected {
            game: GameId::new("wide"),
        });
        let before = night.snapshot().warm_session.map(|s| s.id);
        let player_id = night.snapshot().players[0].id;
        let fx = night.handle(Command::SetPlayerProfile {
            player_id,
            profile: Some("local:ada".into()),
        });
        assert_ne!(night.snapshot().warm_session.map(|s| s.id), before);
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::ToGame {
                command: GameCommand::Prepare { .. },
                ..
            }
        )));
        let wide = night.profile_key(&GameId::new("wide"), player_id).unwrap();
        let other = night.profile_key(&GameId::new("other"), player_id).unwrap();
        assert_eq!(wide.len(), 32);
        assert_ne!(wide, other);
        assert_eq!(
            wide,
            gamenight_protocol::profile_key(&GameId::new("wide"), "local:ada")
        );
        assert!(night.snapshot().players[0].profile_key.is_none());

        // One profile, one player: picking it up elsewhere moves it.
        night.handle(join("b"));
        let b = night.snapshot().players[1].id;
        night.handle(Command::SetPlayerProfile {
            player_id: b,
            profile: Some("local:ada".into()),
        });
        assert!(night.profile_key(&GameId::new("wide"), player_id).is_none());
        assert_eq!(night.profile_key(&GameId::new("wide"), b), Some(wide));

        let carried = night.carry();
        let mut restored = GameNight::default();
        restored.restore(carried);
        assert!(restored.profile_key(&GameId::new("wide"), b).is_some());

        night.handle(Command::SetPlayerProfile {
            player_id: b,
            profile: None,
        });
        assert!(night.profile_key(&GameId::new("wide"), b).is_none());
        let fx = night.handle(Command::SetPlayerProfile {
            player_id: b,
            profile: Some(String::new()),
        });
        assert!(fx.iter().any(|e| matches!(e, Effect::Reject { .. })));
    }

    /// An unsupported party size must not fall back to an unplayable title.
    #[test]
    fn nothing_warms_when_no_game_supports_the_party() {
        let mut night = GameNight::default();
        night.set_library(vec![game("five-plus", 5, 8, None)]);
        for n in ["a", "b"] {
            night.handle(join(n));
        }
        night.handle(Command::GameConnected {
            game: GameId::new("five-plus"),
        });
        assert!(
            night.snapshot().warm_session.is_none(),
            "do not promise a game that requires more humans"
        );
        assert!(night.snapshot().warming.is_none());
        assert_eq!(
            night.snapshot().library.len(),
            1,
            "manual catalog remains available"
        );
    }

    /// Real solo support is advertised by the title's human minimum. A
    /// two-player minimum alone does not advertise a bot implementation.
    #[test]
    fn solo_capable_game_warms_without_inventing_ai_for_other_titles() {
        let mut night = GameNight::default();
        night.set_library(vec![
            game("duo", 2, 4, None),
            game("solo-with-bots", 1, 4, None),
        ]);
        night.handle(join("Ada"));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("solo-with-bots"),
        });
        let seats = prepared_seats(&fx).expect("warms for the party of one");
        assert!(
            matches!(seats[0].occupant, SeatOccupant::Local { .. }),
            "the person keeps their seat"
        );
        assert_eq!(
            seats[1].occupant,
            SeatOccupant::Empty,
            "AI support belongs to the game"
        );
        assert!(seats[2].occupant.is_empty(), "and not one seat more");
        assert!(seats[3].occupant.is_empty());

        // The party itself is untouched: seat 2 is still free for a person.
        assert_eq!(night.seated_count(), 1);
        assert!(night.snapshot().seats[1].occupant.is_empty());
    }

    #[test]
    fn leaving_below_minimum_disposes_ready_session_even_without_alternative() {
        let mut night = GameNight::default();
        night.set_lobby_game(Some(GameId::new("lobby")));
        night.set_library(vec![game("duo", 2, 2, None)]);
        night.handle(join("Ada"));
        night.handle(join("Bob"));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });
        let (_, old) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: old });
        let leaver = night.snapshot().players[1].id;
        let fx = night.handle(Command::LeaveParty { player_id: leaver });
        assert_eq!(disposed_sessions(&fx), vec![old]);
        assert!(night.snapshot().warm_session.is_none());
        assert!(night.snapshot().warming.is_none());
        let late = night.handle(Command::SessionReady { session: old });
        assert!(!late.iter().any(|e| matches!(
            e,
            Effect::ToGame {
                command: GameCommand::Start,
                ..
            }
        )));
        let joined = night.handle(join("Carol"));
        assert!(
            prepared_session(&joined).is_some(),
            "joining makes the retained catalog entry eligible again"
        );
    }

    #[test]
    fn explicit_ai_seat_cannot_satisfy_an_advertised_human_minimum() {
        let mut night = GameNight::default();
        night.set_library(vec![game("duo", 2, 4, None)]);
        night.handle(join("Ada"));
        night.handle(Command::AssignSeat {
            seat: 1,
            occupant: SeatOccupant::Ai,
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("duo"),
        });
        assert!(prepared_session(&fx).is_none());
        assert!(night.snapshot().warming.is_none());
    }

    #[test]
    fn prepare_limits_explicit_ai_to_capacity_without_dropping_humans() {
        let mut night = GameNight::default();
        night.set_library(vec![game("two-slots", 1, 2, None)]);
        night.handle(join("Ada"));
        for seat in [1, 2] {
            night.handle(Command::AssignSeat {
                seat,
                occupant: SeatOccupant::Ai,
            });
        }
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("two-slots"),
        });
        let seats = prepared_seats(&fx).unwrap();
        assert_eq!(
            seats
                .iter()
                .filter(|s| s.occupant == SeatOccupant::Ai)
                .count(),
            1
        );
        assert_eq!(
            night
                .snapshot()
                .seats
                .iter()
                .filter(|s| s.occupant == SeatOccupant::Ai)
                .count(),
            2,
            "party preference stays intact"
        );
        let fx = night.handle(join("Bob"));
        let seats = prepared_seats(&fx).unwrap();
        assert_eq!(
            seats
                .iter()
                .filter(|s| s.occupant.player_id().is_some())
                .count(),
            2
        );
        assert!(seats.iter().all(|s| s.occupant != SeatOccupant::Ai));
    }

    #[test]
    fn snapshot_identifies_duplicate_next_occurrence_before_and_after_prepare() {
        let mut night = GameNight::default();
        night.set_library(vec![game("a", 1, 4, None), game("b", 1, 4, None)]);
        night.handle(join("Ada"));
        night.handle(Command::SetPlaylist {
            entries: ["a", "b", "a"]
                .iter()
                .map(|id| PlaylistEntry {
                    game: GameId::new(*id),
                    title: (*id).into(),
                })
                .collect(),
        });
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("a"),
        });
        let (_, a) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: a });
        assert_eq!(
            night.snapshot().next_game_index,
            Some(1),
            "target known before process connects"
        );
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("b"),
        });
        let (_, b) = prepared_session(&fx).unwrap();
        night.handle(Command::SessionReady { session: b });
        night.handle(Command::Next);
        assert_eq!(
            night.snapshot().next_game_index,
            Some(2),
            "normal rotation uses second A"
        );
        night.handle(Command::QueueNext {
            game: GameId::new("a"),
        });
        let after = night.snapshot();
        let next = after.next_game_index.unwrap();
        assert_eq!(after.playlist.entries[next].game, GameId::new("a"));
        assert_eq!(
            next,
            after.playlist.current.unwrap() + 1,
            "explicit pick is the entry right after the current one"
        );
    }

    #[test]
    fn explicit_pick_and_catalog_update_cannot_keep_an_unsupported_warm_game() {
        let mut night = GameNight::default();
        night.set_library(vec![game("duo", 2, 4, None), game("solo", 1, 4, None)]);
        night.handle(join("Ada"));
        let rejected = night.handle(Command::QueueNext {
            game: GameId::new("duo"),
        });
        assert!(rejected.iter().any(|e| matches!(e, Effect::Reject { .. })));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("solo"),
        });
        let (_, old) = prepared_session(&fx).unwrap();
        let changed = night.add_to_library(game("solo", 2, 4, None));
        assert_eq!(disposed_sessions(&changed), vec![old]);
        assert!(night.snapshot().warm_session.is_none());
    }

    /// A player's project leaves the shelf with them, and the warm session
    /// it had goes too.
    #[test]
    fn a_game_taken_off_the_shelf_is_no_longer_warmed() {
        let mut night = GameNight::default();
        night.set_library(vec![game("solo", 1, 4, None)]);
        night.handle(join("Ada"));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("solo"),
        });
        let (_, warm) = prepared_session(&fx).unwrap();
        let (removed, fx) = night.remove_from_library(&GameId::new("solo"));
        assert!(removed);
        assert_eq!(disposed_sessions(&fx), vec![warm]);
        assert!(night.snapshot().warm_session.is_none());
        assert_eq!(
            night.remove_from_library(&GameId::new("solo")),
            (true, vec![])
        );
    }

    /// A game that never said how many players it needs gets the seats as
    /// they are — filling them would be inventing a requirement.
    #[test]
    fn prepare_leaves_seats_alone_without_a_declared_minimum() {
        let mut night = GameNight::default();
        let mut open = game("open", 2, 4, None);
        open.min_players = None;
        open.max_players = None;
        night.set_library(vec![open]);
        night.handle(join("Ada"));
        let fx = night.handle(Command::GameConnected {
            game: GameId::new("open"),
        });
        let seats = prepared_seats(&fx).expect("warms for the party of one");
        assert!(seats[1..].iter().all(|s| s.occupant.is_empty()));
    }

    /// An empty party fits everything, so the shelf is warm before anyone sits.
    #[test]
    fn an_empty_party_can_still_warm() {
        let mut night = GameNight::default();
        night.set_library(vec![game("quad", 4, 4, None)]);
        night.handle(Command::GameConnected {
            game: GameId::new("quad"),
        });
        assert!(
            night.snapshot().warm_session.is_some(),
            "warming must not wait for the first join"
        );
    }
}

#[cfg(test)]
mod autoplay_tests {
    use super::*;
    use gamenight_protocol::{GameId, GameMeta, PlaylistSnapshot};

    fn game(id: &str, min: u8, max: u8, best: Option<u8>) -> GameMeta {
        GameMeta {
            id: GameId::new(id),
            title: id.to_uppercase(),
            beta: false,
            version: None,
            tagline: None,
            cover: None,
            icon: None,
            screenshot: None,
            live_screenshot: None,
            color: None,
            emoji: None,
            players: None,
            min_players: Some(min),
            max_players: Some(max),
            best_players: best,
            play_with: Default::default(),
            min_phones: None,
            launch: Some(gamenight_protocol::LaunchSpec {
                command: format!("/games/{id}"),
                args: vec![],
                cwd: None,
                env: Default::default(),
            }),
        }
    }

    fn join(night: &mut GameNight, name: &str) {
        night.handle(Command::JoinParty {
            name: name.into(),
            seat: None,
            color: None,
            avatar: None,
            library: Vec::new(),
        });
    }

    fn upcoming(playlist: &PlaylistSnapshot) -> Vec<&str> {
        playlist.entries[playlist.upcoming_start()..]
            .iter()
            .map(|e| e.game.0.as_str())
            .collect()
    }

    /// Start whatever is warm, as if it loaded and the party pressed Next.
    fn play_next(night: &mut GameNight) -> GameId {
        let warm = night.snapshot().warm_session.expect("something warms");
        night.handle(Command::SessionReady { session: warm.id });
        night.handle(Command::Next);
        night.snapshot().active_session.unwrap().game
    }

    fn shelf(night: &mut GameNight, ids: &[&str]) {
        night.set_library(ids.iter().map(|id| game(id, 1, 4, None)).collect());
        for id in ids {
            night.handle(Command::GameConnected {
                game: GameId::new(*id),
            });
        }
    }

    #[test]
    fn the_queue_never_runs_dry() {
        let mut night = GameNight::default();
        shelf(&mut night, &["a", "b", "c", "d", "e", "f", "g"]);
        join(&mut night, "Ada");
        let mut played = Vec::new();
        for _ in 0..20 {
            played.push(play_next(&mut night));
            let playlist = night.snapshot().playlist;
            assert_eq!(upcoming(&playlist).len(), 5, "five games lined up");
            assert!(playlist.entries.len() <= 1 + 8 + 5, "played games trimmed");
        }
        // Autoplay plays everything before repeating anything.
        let first_round: std::collections::HashSet<_> = played[..7].iter().collect();
        assert_eq!(first_round.len(), 7);
    }

    #[test]
    fn picks_play_first_in_the_order_players_queued_them() {
        let mut night = GameNight::default();
        shelf(&mut night, &["a", "b", "c", "d", "e", "f", "g"]);
        join(&mut night, "Ada");
        let playing = play_next(&mut night);
        for id in ["f", "c", "e"] {
            night.handle(Command::QueueGame {
                game: GameId::new(id),
                first: false,
            });
        }
        let playlist = night.snapshot().playlist;
        assert_eq!(playlist.queued, 3);
        assert_eq!(upcoming(&playlist)[..3], ["f", "c", "e"]);
        assert!(upcoming(&playlist).len() > 3, "autoplay follows the picks");
        assert!(
            !upcoming(&playlist)[3..].contains(&"c"),
            "no repeat as autoplay"
        );
        assert_eq!(
            night.snapshot().warm_session.unwrap().game,
            GameId::new("f")
        );
        // Queuing a game that is already in the player queue changes nothing.
        night.handle(Command::QueueGame {
            game: GameId::new("c"),
            first: false,
        });
        assert_eq!(night.snapshot().playlist, playlist);

        assert_eq!(play_next(&mut night), GameId::new("f"));
        assert_eq!(night.snapshot().playlist.queued, 2);
        assert_eq!(play_next(&mut night), GameId::new("c"));
        assert_eq!(play_next(&mut night), GameId::new("e"));
        assert_eq!(night.snapshot().playlist.queued, 0);
        assert_ne!(
            play_next(&mut night),
            playing,
            "autoplay prefers unplayed games"
        );
    }

    #[test]
    fn autoplay_recommends_unplayed_games_that_suit_the_party() {
        let mut night = GameNight::default();
        join(&mut night, "Ada");
        join(&mut night, "Bo");
        night.set_library(vec![
            game("duel", 2, 2, Some(2)),
            game("party", 2, 8, Some(6)),
            game("solo", 1, 1, Some(1)),
            game("trio", 1, 4, Some(3)),
        ]);
        let playlist = night.snapshot().playlist;
        assert_eq!(upcoming(&playlist), ["duel", "trio", "party"]);
        // A third player: the duel no longer fits and leaves autoplay.
        join(&mut night, "Cy");
        let playlist = night.snapshot().playlist;
        assert_eq!(upcoming(&playlist), ["trio", "party"]);
    }

    #[test]
    fn the_player_queue_survives_a_host_restart() {
        let mut night = GameNight::default();
        shelf(&mut night, &["a", "b", "c", "d", "e", "f", "g"]);
        join(&mut night, "Ada");
        play_next(&mut night);
        night.handle(Command::QueueGame {
            game: GameId::new("g"),
            first: false,
        });
        let carry = night.carry();
        assert_eq!(carry.playlist[0].game, GameId::new("g"));
        let mut restarted = GameNight::default();
        restarted.set_library(night.snapshot().library);
        restarted.restore(carry);
        let playlist = restarted.snapshot().playlist;
        assert_eq!(playlist.queued, 1);
        assert_eq!(upcoming(&playlist)[0], "g");
        assert_eq!(upcoming(&playlist).len(), 5);
    }
}
