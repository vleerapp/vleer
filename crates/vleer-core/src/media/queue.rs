use crate::data::{
    catalog,
    db::Database,
    models::{Cuid, ItemKind, Song},
};
use anyhow::Context;
use parking_lot::Mutex;
use rand::seq::SliceRandom;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use tracing::{debug, warn};

const STATION_LOW: usize = 15;
const STATION_REMEMBERED: usize = 50;

struct Station {
    id: String,
    pending: VecDeque<Cuid>,
    fetching: bool,
}

struct QueueState {
    items: Vec<Cuid>,
    current_index: Option<usize>,
    shuffle: bool,
    shuffle_order: Vec<usize>,
    shuffle_position: Option<usize>,
    repeat_mode: RepeatMode,
    current_song: RefCell<Option<(Cuid, Song)>>,
    current_playlist_id: Option<Cuid>,
    station: Option<Station>,
    primed: Option<Station>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl QueueState {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            current_index: None,
            shuffle: false,
            shuffle_order: Vec::new(),
            shuffle_position: None,
            repeat_mode: RepeatMode::Off,
            current_song: RefCell::new(None),
            current_playlist_id: None,
            station: None,
            primed: None,
        }
    }

    pub fn add_song(&mut self, song_id: Cuid) {
        let new_idx = self.items.len();
        self.items.push(song_id);

        if self.current_index.is_none() {
            self.current_index = Some(0);
        }

        if self.shuffle {
            if let Some(pos) = self.shuffle_position {
                let tail: Vec<usize> = self.shuffle_order.drain(pos + 1..).collect();
                self.shuffle_order.push(new_idx);
                self.shuffle_order.extend(tail);
            } else {
                self.shuffle_order.push(new_idx);
            }
        }

        debug!("Added song to queue. Queue size: {}", self.items.len());
    }

    fn prime_station(&mut self, id: String, songs: Vec<Cuid>) {
        self.primed = Some(Station {
            id,
            pending: songs.into(),
            fetching: false,
        });
    }

    fn start_station(&mut self, song_ids: &[Cuid]) {
        let starts = |station: &mut Station| station.pending.front() == song_ids.first();
        if song_ids.len() == 1
            && let Some(mut station) = self.primed.take_if(starts)
        {
            station.pending.pop_front();
            self.station = Some(station);
        }
    }

    fn has_upcoming(&self) -> bool {
        let (position, len) = if self.shuffle {
            (self.shuffle_position, self.shuffle_order.len())
        } else {
            (self.current_index, self.items.len())
        };
        position.is_some_and(|position| position + 1 < len)
    }

    fn feed_station(&mut self) {
        if self.has_upcoming() {
            return;
        }
        if let Some(song_id) = self
            .station
            .as_mut()
            .and_then(|station| station.pending.pop_front())
        {
            self.add_song(song_id);
        }
    }

    fn extend_station(&mut self, id: &str, songs: Vec<Cuid>) {
        let recent = self.items.len().saturating_sub(STATION_REMEMBERED);
        let current = self.get_current_song_id();
        let Some(station) = self.station.as_mut().filter(|station| station.id == id) else {
            return;
        };
        station.fetching = false;
        let mut fresh: Vec<Cuid> = songs
            .iter()
            .filter(|song| !self.items[recent..].contains(song) && !station.pending.contains(song))
            .cloned()
            .collect();
        if fresh.is_empty() && station.pending.is_empty() {
            fresh = songs
                .into_iter()
                .filter(|song| Some(song) != current.as_ref())
                .collect();
        }
        station.pending.extend(fresh);
        self.feed_station();
    }

    fn clear_upcoming(&mut self) {
        let current = self.get_current_song_id();
        let station = self.station.take();
        self.clear();
        self.current_playlist_id = None;
        if let Some(current) = current {
            self.add_songs(vec![current]);
        }
        self.station = station;
        self.feed_station();
    }

    pub fn add_song_at(&mut self, song_id: Cuid, position: usize) {
        self.add_song_at_offset(song_id, position, 0);
    }

    fn add_song_at_offset(&mut self, song_id: Cuid, position: usize, shuffle_offset: usize) {
        let position = position.min(self.items.len());
        self.items.insert(position, song_id);

        if let Some(current) = self.current_index
            && position <= current
        {
            self.current_index = Some(current + 1);
        }

        if self.shuffle {
            for idx in self.shuffle_order.iter_mut() {
                if *idx >= position {
                    *idx += 1;
                }
            }
            if let Some(pos) = self.shuffle_position {
                let insert_at = (pos + 1 + shuffle_offset).min(self.shuffle_order.len());
                self.shuffle_order.insert(insert_at, position);
            } else {
                self.shuffle_order.push(position);
            }
        }

        debug!(
            "Added song to queue at position {}. Queue size: {}",
            position,
            self.items.len()
        );
    }

    pub fn add_song_next(&mut self, song_id: Cuid) {
        let insert_pos = match self.current_index {
            Some(idx) => idx + 1,
            None => 0,
        };
        self.add_song_at(song_id, insert_pos);
    }

    pub fn add_songs_next(&mut self, song_ids: Vec<Cuid>) {
        let insert_pos = match self.current_index {
            Some(idx) => idx + 1,
            None => 0,
        };
        for (i, song_id) in song_ids.into_iter().enumerate() {
            self.add_song_at_offset(song_id, insert_pos + i, i);
        }
    }

    pub fn add_songs(&mut self, song_ids: Vec<Cuid>) {
        let was_empty = self.items.is_empty();
        let start_idx = self.items.len();
        let count = song_ids.len();
        if was_empty {
            self.start_station(&song_ids);
        }
        self.items.extend(song_ids);

        if self.shuffle {
            let mut new_indices: Vec<usize> = (start_idx..self.items.len()).collect();
            new_indices.shuffle(&mut rand::rng());

            if let Some(pos) = self.shuffle_position {
                let tail: Vec<usize> = self.shuffle_order.drain(pos + 1..).collect();
                self.shuffle_order.extend(new_indices);
                self.shuffle_order.extend(tail);
            } else {
                self.shuffle_order.extend(new_indices);
                if !self.shuffle_order.is_empty() {
                    self.shuffle_position = Some(0);
                    self.current_index = self.shuffle_order.first().copied();
                }
            }
        } else if was_empty && !self.items.is_empty() {
            self.current_index = Some(0);
        }

        debug!(
            "Added {} songs to queue. Queue size: {}",
            count,
            self.items.len()
        );
    }

    pub fn get_current_song(&self, db: &Database) -> Option<Song> {
        let song_id = self
            .current_index
            .and_then(|idx| self.items.get(idx).cloned())?;

        {
            let cache: std::cell::Ref<'_, Option<(Cuid, Song)>> = self.current_song.borrow();
            if let Some((cached_id, cached_song)) = cache.as_ref()
                && cached_id == &song_id
            {
                return Some(cached_song.clone());
            }
        }

        let song = db.get_song(&song_id).ok().flatten()?;

        *self.current_song.borrow_mut() = Some((song_id, song.clone()));

        Some(song)
    }

    pub fn reset_current_song_cache(&self) {
        *self.current_song.borrow_mut() = None;
    }

    pub fn invalidate_current_song_cache(&self) {
        let mut cache = self.current_song.borrow_mut();
        if cache
            .as_ref()
            .is_some_and(|(_, song)| song.image_id.is_none())
        {
            *cache = None;
        }
    }

    pub fn replace_songs(&mut self, remapped: &[(Cuid, Cuid)], deleted: &[Cuid]) {
        let current_replaced = self
            .get_current_song_id()
            .is_some_and(|id| remapped.iter().any(|(old, _)| *old == id));
        for item in &mut self.items {
            if let Some((_, new)) = remapped.iter().find(|(old, _)| old == item) {
                *item = new.clone();
            }
        }
        if current_replaced {
            *self.current_song.borrow_mut() = None;
        }
        let mut index = self.items.len();
        while index > 0 {
            index -= 1;
            if Some(index) != self.current_index && deleted.contains(&self.items[index]) {
                self.remove_at(index);
            }
        }
    }

    pub fn get_current_song_id(&self) -> Option<Cuid> {
        self.current_index
            .and_then(|idx| self.items.get(idx).cloned())
    }

    pub fn set_current_song_cache(&self, song_id: Cuid, song: Song) {
        *self.current_song.borrow_mut() = Some((song_id, song));
    }

    pub fn next(&mut self) -> Option<Cuid> {
        if self.items.is_empty() {
            return None;
        }
        if self.repeat_mode == RepeatMode::One {
            return self.get_current_song_id();
        }

        if self.shuffle {
            if self.shuffle_order.is_empty() {
                return None;
            }
            let next_pos = self.shuffle_position.map(|p| p + 1).unwrap_or(0);

            match self.repeat_mode {
                RepeatMode::One => unreachable!(),
                RepeatMode::All => {
                    let wrapped = next_pos % self.shuffle_order.len();
                    self.shuffle_position = Some(wrapped);
                    self.current_index = self.shuffle_order.get(wrapped).copied();
                }
                RepeatMode::Off => {
                    if next_pos < self.shuffle_order.len() {
                        self.shuffle_position = Some(next_pos);
                        self.current_index = self.shuffle_order.get(next_pos).copied();
                    } else {
                        return None;
                    }
                }
            }

            *self.current_song.borrow_mut() = None;
            debug!(
                "Shuffle next. Position: {:?}, Item index: {:?}",
                self.shuffle_position, self.current_index
            );
            return self.get_current_song_id();
        }

        match self.repeat_mode {
            RepeatMode::One => unreachable!(),
            RepeatMode::All => {
                if let Some(idx) = self.current_index {
                    self.current_index = Some((idx + 1) % self.items.len());
                } else {
                    self.current_index = Some(0);
                }
            }
            RepeatMode::Off => {
                if let Some(idx) = self.current_index {
                    if idx + 1 < self.items.len() {
                        self.current_index = Some(idx + 1);
                    } else {
                        return None;
                    }
                } else {
                    self.current_index = Some(0);
                }
            }
        }
        debug!("Moved to next song. Index: {:?}", self.current_index);
        *self.current_song.borrow_mut() = None;
        self.get_current_song_id()
    }

    pub fn previous(&mut self) -> Option<Cuid> {
        if self.items.is_empty() {
            return None;
        }
        if self.repeat_mode == RepeatMode::One {
            return self.get_current_song_id();
        }

        if self.shuffle {
            if self.shuffle_order.is_empty() {
                return None;
            }

            match self.shuffle_position {
                Some(pos) if pos > 0 => {
                    self.shuffle_position = Some(pos - 1);
                    self.current_index = self.shuffle_order.get(pos - 1).copied();
                }
                Some(_) => {
                    if self.repeat_mode == RepeatMode::All {
                        let last = self.shuffle_order.len() - 1;
                        self.shuffle_position = Some(last);
                        self.current_index = self.shuffle_order.get(last).copied();
                    } else {
                        return None;
                    }
                }
                None => {
                    let last = self.shuffle_order.len() - 1;
                    self.shuffle_position = Some(last);
                    self.current_index = self.shuffle_order.get(last).copied();
                }
            }

            *self.current_song.borrow_mut() = None;
            debug!(
                "Shuffle previous. Position: {:?}, Item index: {:?}",
                self.shuffle_position, self.current_index
            );
            return self.get_current_song_id();
        }

        match self.repeat_mode {
            RepeatMode::One => unreachable!(),
            RepeatMode::All => {
                if let Some(idx) = self.current_index {
                    if idx == 0 {
                        self.current_index = Some(self.items.len() - 1);
                    } else {
                        self.current_index = Some(idx - 1);
                    }
                } else {
                    self.current_index = Some(0);
                }
            }
            RepeatMode::Off => {
                if let Some(idx) = self.current_index {
                    if idx > 0 {
                        self.current_index = Some(idx - 1);
                    } else {
                        return None;
                    }
                } else {
                    self.current_index = Some(0);
                }
            }
        }
        debug!("Moved to previous song. Index: {:?}", self.current_index);
        *self.current_song.borrow_mut() = None;
        self.get_current_song_id()
    }

    pub fn display_to_items_index(&self, display_idx: usize) -> usize {
        if self.shuffle && !self.shuffle_order.is_empty() {
            self.shuffle_order
                .get(display_idx)
                .copied()
                .unwrap_or(display_idx)
        } else {
            display_idx
        }
    }

    pub fn set_current_index_display(&mut self, display_idx: usize, db: &Database) -> Option<Song> {
        let real_idx = self.display_to_items_index(display_idx);
        self.set_current_index(real_idx, db)
    }

    pub fn remove_at_display(&mut self, display_idx: usize) -> Option<Cuid> {
        let real_idx = self.display_to_items_index(display_idx);
        self.remove_at(real_idx)
    }

    pub fn move_song_display(&mut self, from_display: usize, to_display: usize) {
        if !self.shuffle || self.shuffle_order.is_empty() {
            self.move_song(from_display, to_display);
            return;
        }
        if from_display == to_display
            || from_display >= self.shuffle_order.len()
            || to_display >= self.shuffle_order.len()
        {
            return;
        }

        let entry = self.shuffle_order.remove(from_display);
        self.shuffle_order.insert(to_display, entry);

        if let Some(pos) = self.shuffle_position {
            self.shuffle_position = Some(if pos == from_display {
                to_display
            } else if from_display < to_display {
                if pos > from_display && pos <= to_display {
                    pos - 1
                } else {
                    pos
                }
            } else {
                if pos >= to_display && pos < from_display {
                    pos + 1
                } else {
                    pos
                }
            });
        }

        debug!(
            "Moved song from display {} to {}. Queue size: {}",
            from_display,
            to_display,
            self.items.len()
        );
    }

    pub fn set_current_index(&mut self, index: usize, db: &Database) -> Option<Song> {
        if index < self.items.len() {
            self.current_index = Some(index);
            if self.shuffle
                && let Some(pos) = self.shuffle_order.iter().position(|&x| x == index)
            {
                self.shuffle_position = Some(pos);
            }
            debug!("Set current index to {}", index);
            *self.current_song.borrow_mut() = None;
            self.get_current_song(db)
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.current_index = None;
        self.shuffle_order.clear();
        self.shuffle_position = None;
        self.station = None;
        *self.current_song.borrow_mut() = None;
        debug!("Queue cleared");
    }

    pub fn remove_at(&mut self, index: usize) -> Option<Cuid> {
        if index < self.items.len() {
            let item = self.items.remove(index);

            if self.shuffle {
                if let Some(shuffle_pos) = self.shuffle_order.iter().position(|&x| x == index) {
                    self.shuffle_order.remove(shuffle_pos);
                    if let Some(curr_pos) = self.shuffle_position {
                        if shuffle_pos < curr_pos {
                            self.shuffle_position = Some(curr_pos - 1);
                        } else if shuffle_pos == curr_pos {
                            if self.shuffle_order.is_empty() {
                                self.shuffle_position = None;
                            } else if curr_pos >= self.shuffle_order.len() {
                                self.shuffle_position = Some(self.shuffle_order.len() - 1);
                            }
                        }
                    }
                }
                for idx in self.shuffle_order.iter_mut() {
                    if *idx > index {
                        *idx -= 1;
                    }
                }
                self.current_index = self
                    .shuffle_position
                    .and_then(|pos| self.shuffle_order.get(pos).copied());
            } else {
                if let Some(current) = self.current_index {
                    if current == index {
                        if self.items.is_empty() {
                            self.current_index = None;
                        } else if current >= self.items.len() {
                            self.current_index = Some(self.items.len() - 1);
                        }
                    } else if current > index {
                        self.current_index = Some(current - 1);
                    }
                }
            }

            debug!(
                "Removed song at index {}. Queue size: {}",
                index,
                self.items.len()
            );
            Some(item)
        } else {
            None
        }
    }

    pub fn get_items(&self) -> Vec<Cuid> {
        if self.shuffle && !self.shuffle_order.is_empty() {
            self.shuffle_order
                .iter()
                .filter_map(|&i| self.items.get(i).cloned())
                .collect()
        } else {
            self.items.clone()
        }
    }

    pub fn move_song(&mut self, from: usize, to: usize) {
        if from == to || from >= self.items.len() || to >= self.items.len() {
            return;
        }

        let item = self.items.remove(from);
        self.items.insert(to, item);

        if let Some(current) = self.current_index {
            self.current_index = Some(if current == from {
                to
            } else if from < to {
                if current > from && current <= to {
                    current - 1
                } else {
                    current
                }
            } else {
                if current >= to && current < from {
                    current + 1
                } else {
                    current
                }
            });
        }

        if self.shuffle {
            self.shuffle_order = self
                .shuffle_order
                .iter()
                .map(|&idx| {
                    if idx == from {
                        to
                    } else if from < to {
                        if idx > from && idx <= to {
                            idx - 1
                        } else {
                            idx
                        }
                    } else {
                        if idx >= to && idx < from {
                            idx + 1
                        } else {
                            idx
                        }
                    }
                })
                .collect();
        }

        *self.current_song.borrow_mut() = None;
        debug!(
            "Moved song from {} to {}. Queue size: {}",
            from,
            to,
            self.items.len()
        );
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        self.shuffle = shuffle;
        if shuffle {
            self.regenerate_shuffle_order();
        }
        debug!("Shuffle set to: {}", shuffle);
    }

    fn regenerate_shuffle_order(&mut self) {
        if self.items.is_empty() {
            self.shuffle_order.clear();
            self.shuffle_position = None;
            return;
        }

        let mut order: Vec<usize> = (0..self.items.len()).collect();
        if self.station.is_some() {
            self.shuffle_order = order;
            self.shuffle_position = self.current_index;
            return;
        }
        order.shuffle(&mut rand::rng());

        if let Some(current) = self.current_index
            && let Some(pos) = order.iter().position(|&x| x == current)
        {
            order.swap(0, pos);
        }

        self.shuffle_order = order;
        self.shuffle_position = if self.current_index.is_some() {
            Some(0)
        } else {
            None
        };
    }

    pub fn next_manual(&mut self) -> Option<Cuid> {
        if self.repeat_mode == RepeatMode::One {
            let saved = self.repeat_mode;
            self.repeat_mode = RepeatMode::Off;
            let result = self.next();
            self.repeat_mode = saved;
            result
        } else {
            self.next()
        }
    }

    pub fn previous_manual(&mut self) -> Option<Cuid> {
        if self.repeat_mode == RepeatMode::One {
            let saved = self.repeat_mode;
            self.repeat_mode = RepeatMode::Off;
            let result = self.previous();
            self.repeat_mode = saved;
            result
        } else {
            self.previous()
        }
    }

    pub fn get_current_display_index(&self) -> Option<usize> {
        if self.shuffle {
            self.shuffle_position
        } else {
            self.current_index
        }
    }

    pub fn get_shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn get_repeat_mode(&self) -> RepeatMode {
        self.repeat_mode
    }

    pub fn cycle_repeat_mode(&mut self) {
        self.repeat_mode = match self.repeat_mode {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
        debug!("Repeat mode: {:?}", self.repeat_mode);
    }

    pub fn peek_next(&self) -> Option<Cuid> {
        if self.items.is_empty() || self.repeat_mode == RepeatMode::One {
            return None;
        }
        if self.shuffle {
            let len = self.shuffle_order.len();
            if len == 0 {
                return None;
            }
            let next_pos = self.shuffle_position.map(|p| p + 1).unwrap_or(0);
            let pos = match self.repeat_mode {
                RepeatMode::All => next_pos % len,
                _ if next_pos < len => next_pos,
                _ => return None,
            };
            return self
                .shuffle_order
                .get(pos)
                .and_then(|index| self.items.get(*index).cloned());
        }
        let len = self.items.len();
        let index = match (self.repeat_mode, self.current_index) {
            (RepeatMode::All, Some(index)) => (index + 1) % len,
            (_, Some(index)) if index + 1 < len => index + 1,
            (_, Some(_)) => return None,
            (_, None) => 0,
        };
        self.items.get(index).cloned()
    }

    pub fn has_next(&self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        if self.shuffle {
            match self.repeat_mode {
                RepeatMode::One | RepeatMode::All => true,
                RepeatMode::Off => {
                    if let Some(pos) = self.shuffle_position {
                        pos + 1 < self.shuffle_order.len()
                    } else {
                        !self.shuffle_order.is_empty()
                    }
                }
            }
        } else {
            match self.repeat_mode {
                RepeatMode::One | RepeatMode::All => true,
                RepeatMode::Off => {
                    if let Some(idx) = self.current_index {
                        idx + 1 < self.items.len()
                    } else {
                        !self.items.is_empty()
                    }
                }
            }
        }
    }

    pub fn has_previous(&self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        if self.shuffle {
            match self.repeat_mode {
                RepeatMode::One | RepeatMode::All => true,
                RepeatMode::Off => {
                    if let Some(pos) = self.shuffle_position {
                        pos > 0
                    } else {
                        false
                    }
                }
            }
        } else {
            match self.repeat_mode {
                RepeatMode::One | RepeatMode::All => true,
                RepeatMode::Off => {
                    if let Some(idx) = self.current_index {
                        idx > 0
                    } else {
                        false
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct Queue {
    state: Arc<Mutex<QueueState>>,
    db: Database,
}

gpui_global!(Queue);

impl Queue {
    pub fn new(db: Database) -> Self {
        Self {
            state: Arc::new(Mutex::new(QueueState::new())),
            db,
        }
    }

    pub fn add_song(&self, song_id: Cuid) {
        self.state.lock().add_song(song_id);
    }

    pub fn add_song_at(&self, song_id: Cuid, position: usize) {
        self.state.lock().add_song_at(song_id, position);
    }

    pub fn add_song_next(&self, song_id: Cuid) {
        self.state.lock().add_song_next(song_id);
    }

    pub fn add_songs_next(&self, song_ids: Vec<Cuid>) {
        self.state.lock().add_songs_next(song_ids);
    }

    pub fn add_songs(&self, song_ids: Vec<Cuid>) {
        self.change(|state| state.add_songs(song_ids));
    }

    pub fn prime_station(&self, station_id: String, songs: Vec<Cuid>) {
        self.state.lock().prime_station(station_id, songs);
    }

    pub fn clear_upcoming(&self) {
        self.change(QueueState::clear_upcoming);
    }

    fn change<T>(&self, apply: impl FnOnce(&mut QueueState) -> T) -> T {
        let result = {
            let mut state = self.state.lock();
            let result = apply(&mut state);
            state.feed_station();
            result
        };
        self.refill_station();
        result
    }

    fn refill_station(&self) {
        let id = {
            let mut state = self.state.lock();
            let Some(station) = state.station.as_mut() else {
                return;
            };
            if station.fetching || station.pending.len() >= STATION_LOW {
                return;
            }
            station.fetching = true;
            station.id.clone()
        };
        let queue = self.clone();
        std::thread::spawn(move || {
            let songs = queue.station_songs(&id).unwrap_or_else(|e| {
                warn!("could not get more station songs: {e:#}");
                Vec::new()
            });
            queue.state.lock().extend_station(&id, songs);
        });
    }

    fn station_songs(&self, station_id: &str) -> anyhow::Result<Vec<Cuid>> {
        let server = catalog::source(&self.db)?.context("no Apple Music source is set up")?;
        let songs = catalog::request(&self.db, &server, |catalog| {
            catalog.tracks(ItemKind::Playlist, station_id)
        })?;
        catalog::playable(&self.db, &songs)
    }

    pub fn get_current_song(&self) -> Option<Song> {
        self.state.lock().get_current_song(&self.db)
    }

    pub fn reset_current_song_cache(&self) {
        self.state.lock().reset_current_song_cache();
    }

    pub fn invalidate_current_song_cache(&self) {
        self.state.lock().invalidate_current_song_cache();
    }

    pub fn replace_songs(&self, remapped: &[(Cuid, Cuid)], deleted: &[Cuid]) {
        self.state.lock().replace_songs(remapped, deleted);
    }

    pub fn get_current_song_id(&self) -> Option<Cuid> {
        self.state.lock().get_current_song_id()
    }

    pub fn set_current_song_cache(&self, song_id: Cuid, song: Song) {
        self.state.lock().set_current_song_cache(song_id, song);
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&self) -> Option<Cuid> {
        self.change(QueueState::next)
    }

    pub fn previous(&self) -> Option<Cuid> {
        self.state.lock().previous()
    }

    pub fn peek_next(&self) -> Option<Cuid> {
        self.state.lock().peek_next()
    }

    pub fn upcoming(&self) -> Option<Cuid> {
        let state = self.state.lock();
        if state.repeat_mode == RepeatMode::One {
            state.get_current_song_id()
        } else {
            state.peek_next()
        }
    }

    pub fn display_to_items_index(&self, display_idx: usize) -> usize {
        self.state.lock().display_to_items_index(display_idx)
    }

    pub fn set_current_index_display(&self, display_idx: usize) -> Option<Song> {
        self.change(|state| state.set_current_index_display(display_idx, &self.db))
    }

    pub fn remove_at_display(&self, display_idx: usize) -> Option<Cuid> {
        self.change(|state| state.remove_at_display(display_idx))
    }

    pub fn move_song_display(&self, from_display: usize, to_display: usize) {
        self.change(|state| state.move_song_display(from_display, to_display));
    }

    pub fn set_current_index(&self, index: usize) -> Option<Song> {
        self.change(|state| state.set_current_index(index, &self.db))
    }

    pub fn clear(&self) {
        self.state.lock().clear();
    }

    pub fn remove_at(&self, index: usize) -> Option<Cuid> {
        self.change(|state| state.remove_at(index))
    }

    pub fn get_items(&self) -> Vec<Cuid> {
        self.state.lock().get_items()
    }

    pub fn move_song(&self, from: usize, to: usize) {
        self.change(|state| state.move_song(from, to));
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        self.state.lock().set_shuffle(shuffle);
    }

    pub fn next_manual(&self) -> Option<Cuid> {
        self.change(QueueState::next_manual)
    }

    pub fn previous_manual(&self) -> Option<Cuid> {
        self.state.lock().previous_manual()
    }

    pub fn get_current_display_index(&self) -> Option<usize> {
        self.state.lock().get_current_display_index()
    }

    pub fn get_shuffle(&self) -> bool {
        self.state.lock().get_shuffle()
    }

    pub fn get_repeat_mode(&self) -> RepeatMode {
        self.state.lock().get_repeat_mode()
    }

    pub fn cycle_repeat_mode(&self) {
        self.state.lock().cycle_repeat_mode();
    }

    pub fn has_next(&self) -> bool {
        self.state.lock().has_next()
    }

    pub fn has_previous(&self) -> bool {
        self.state.lock().has_previous()
    }

    pub fn current_playlist_id(&self) -> Option<Cuid> {
        self.state.lock().current_playlist_id.clone()
    }

    pub fn set_current_playlist_id(&self, id: Option<Cuid>) {
        self.state.lock().current_playlist_id = id;
    }
}

#[cfg(test)]
mod tests {
    use super::{Cuid, QueueState};

    fn ids(names: &[&str]) -> Vec<Cuid> {
        names
            .iter()
            .map(|name| Cuid::from(name.to_string()))
            .collect()
    }

    fn started() -> QueueState {
        let mut queue = QueueState::new();
        queue.prime_station("ra.1".into(), ids(&["a", "b", "c"]));
        queue.clear();
        queue.add_songs(ids(&["a"]));
        queue.feed_station();
        queue
    }

    fn advance(queue: &mut QueueState) -> Option<Cuid> {
        let next = queue.next();
        queue.feed_station();
        next
    }

    #[test]
    fn station_shows_one_upcoming_song_and_keeps_going() {
        let mut queue = started();
        assert_eq!(queue.get_items(), ids(&["a", "b"]));

        assert_eq!(advance(&mut queue), ids(&["b"]).pop());
        assert_eq!(queue.get_items(), ids(&["a", "b", "c"]));

        queue.extend_station("ra.1", ids(&["c", "d"]));
        assert_eq!(advance(&mut queue), ids(&["c"]).pop());
        assert_eq!(advance(&mut queue), ids(&["d"]).pop());
    }

    #[test]
    fn station_survives_shuffle_and_clearing_upcoming() {
        let mut queue = started();
        advance(&mut queue);
        queue.set_shuffle(true);
        assert_eq!(queue.get_items(), ids(&["a", "b", "c"]));

        queue.extend_station("ra.1", ids(&["d"]));
        queue.clear_upcoming();
        assert_eq!(queue.get_items(), ids(&["b", "d"]));
    }

    #[test]
    fn playing_something_else_ends_the_station() {
        let mut queue = started();
        queue.clear();
        queue.add_songs(ids(&["x"]));
        queue.feed_station();
        assert_eq!(queue.get_items(), ids(&["x"]));
    }
}
