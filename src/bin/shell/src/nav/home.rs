//! The Home screen: its top bar and tabs, Home's tab (moving a tile on
//! it too) and the Apps tab. The Live tab's content is the shell's
//! (`Effect::Live`).

use super::*;

/// What can have focus in the top bar, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopItem {
    Music,
    Tab(Tab),
    Quick,
    Settings,
}

impl Nav {
    fn top_items(music: bool) -> Vec<TopItem> {
        let mut items = Vec::new();
        if music {
            items.push(TopItem::Music);
        }
        items.extend(Tab::ALL.map(TopItem::Tab));
        items.extend([TopItem::Quick, TopItem::Settings]);
        items
    }

    fn top_item(&self) -> TopItem {
        match self.home_top {
            TOP_MUSIC => TopItem::Music,
            TOP_QUICK => TopItem::Quick,
            TOP_SETTINGS => TopItem::Settings,
            _ => TopItem::Tab(self.tab),
        }
    }

    /// Left or Right in the top bar: a tab focused is the tab shown.
    fn top_step(&mut self, d: i32, music: bool) -> Vec<Effect> {
        let items = Self::top_items(music);
        let Some(at) = items.iter().position(|i| *i == self.top_item()) else {
            return vec![];
        };
        let Some(next) = step(at, items.len(), d) else {
            return vec![];
        };
        match items[next] {
            TopItem::Music => self.home_top = TOP_MUSIC,
            TopItem::Quick => self.home_top = TOP_QUICK,
            TopItem::Settings => self.home_top = TOP_SETTINGS,
            TopItem::Tab(t) => {
                self.home_top = TOP_TAB;
                self.tab = t;
            }
        }
        vec![Effect::Moved]
    }

    /// Down from the top bar (or OK on a tab): into the tab's content.
    fn enter_tab(&mut self, c: &Counts) -> Vec<Effect> {
        self.home_zone = match self.tab {
            Tab::Home if c.featured > 0 => HomeZone::Featured,
            Tab::Apps if c.all_apps == 0 => return vec![],
            _ => HomeZone::Apps,
        };
        vec![Effect::Moved]
    }

    pub(super) fn handle_home(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        use HomeZone::*;
        if self.home_zone == Top {
            return self.handle_top(action, c);
        }
        match self.tab {
            Tab::Home => self.handle_home_tab(action, c),
            Tab::Live => vec![Effect::Live(action)],
            Tab::Apps => self.handle_all_apps(action, c),
        }
    }

    fn handle_top(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        match action {
            Action::Left => self.top_step(-1, c.music),
            Action::Right => self.top_step(1, c.music),
            Action::Down => self.enter_tab(c),
            Action::Ok => match self.home_top {
                TOP_SETTINGS => vec![Effect::OpenUri("settings:")],
                TOP_MUSIC => vec![Effect::OpenPlayer],
                TOP_QUICK => {
                    self.open_quick();
                    vec![Effect::Moved]
                }
                _ => self.enter_tab(c),
            },
            // Back from another tab: Home's, on its apps.
            Action::Back => {
                self.tab = Tab::Home;
                self.home_zone = HomeZone::Apps;
                self.home_app = 0;
                vec![Effect::Moved]
            }
            _ => vec![],
        }
    }

    /// Up out of a tab's content: its tab in the top bar.
    pub fn focus_tabs(&mut self) {
        self.home_zone = HomeZone::Top;
        self.home_top = TOP_TAB;
    }

    fn handle_home_tab(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        use HomeZone::*;
        let moved = vec![Effect::Moved];
        match (self.home_zone, action) {
            (Featured, Action::Left | Action::Right) if c.featured > 1 => {
                vec![Effect::FeaturedStep(if action == Action::Left {
                    -1
                } else {
                    1
                })]
            }
            (Featured, Action::Up) => {
                self.focus_tabs();
                moved
            }
            (Featured, Action::Down) => {
                self.home_zone = Apps;
                moved
            }
            (Featured, Action::Ok) => vec![Effect::Watch],
            (Apps, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_app, c.home_apps, d) {
                    Some(i) => {
                        self.home_app = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Apps, Action::Up) if c.featured > 0 => {
                self.home_zone = Featured;
                moved
            }
            (Apps, Action::Up) => {
                self.focus_tabs();
                moved
            }
            (Apps, Action::Down) if !c.home_rows.is_empty() => {
                self.home_zone = Rows;
                self.home_card = (0, 0);
                moved
            }
            (Rows, Action::Up) if self.home_card.0 == 0 => {
                self.home_zone = Apps;
                moved
            }
            (Rows, Action::Up | Action::Down) => {
                let d = if action == Action::Up { -1 } else { 1 };
                match step(self.home_card.0, c.home_rows.len(), d) {
                    Some(r) => {
                        // The same column, as far as the row goes.
                        self.home_card =
                            (r, self.home_card.1.min(c.home_rows[r].saturating_sub(1)));
                        moved
                    }
                    None => vec![],
                }
            }
            (Rows, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                let len = c.home_rows.get(self.home_card.0).copied().unwrap_or(0);
                match step(self.home_card.1, len, d) {
                    Some(i) => {
                        self.home_card.1 = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Rows, Action::Ok)
                if c.home_rows
                    .get(self.home_card.0)
                    .is_some_and(|&n| self.home_card.1 < n) =>
            {
                vec![Effect::OpenCard {
                    row: self.home_card.0,
                    card: self.home_card.1,
                }]
            }
            (Apps, Action::Ok) if self.home_app < c.home_apps => {
                vec![Effect::LaunchHome(self.home_app)]
            }
            // Back on Home returns focus to the start of the apps row.
            (_, Action::Back) => {
                if self.home_zone == Apps && self.home_app == 0 {
                    vec![]
                } else {
                    self.home_zone = Apps;
                    self.home_app = 0;
                    moved
                }
            }
            _ => vec![],
        }
    }

    /// Moving a tile along Home's row: Left and Right move it, OK keeps the new place, Back puts it back, Down
    /// takes it off Home, Up uninstalls it (a sandboxed app's, after a
    /// question: the shell decides).
    pub(super) fn handle_moving(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        match action {
            Action::Left | Action::Right => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_app, c.home_apps, d) {
                    Some(i) => {
                        self.home_app = i;
                        vec![Effect::MoveApp(d)]
                    }
                    None => vec![],
                }
            }
            Action::Ok => {
                self.home_moving = false;
                vec![Effect::MoveDone(true)]
            }
            Action::Back => {
                self.home_moving = false;
                vec![Effect::MoveDone(false)]
            }
            Action::Down => {
                self.home_moving = false;
                vec![Effect::MoveRemove]
            }
            Action::Up => vec![Effect::MoveUninstall],
            _ => vec![],
        }
    }

    /// The Apps tab's grid: Up from its first row, or Back, goes to the
    /// tabs.
    fn handle_all_apps(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        let i = self.all_apps;
        let next = match action {
            Action::Back => {
                self.focus_tabs();
                return vec![Effect::Moved];
            }
            Action::Up if i < ALL_APPS_COLUMNS => {
                self.focus_tabs();
                return vec![Effect::Moved];
            }
            Action::Ok if i < c.all_apps => return vec![Effect::LaunchApp(i)],
            Action::Left if !i.is_multiple_of(ALL_APPS_COLUMNS) => Some(i - 1),
            Action::Right if i % ALL_APPS_COLUMNS < ALL_APPS_COLUMNS - 1 && i + 1 < c.all_apps => {
                Some(i + 1)
            }
            Action::Up => i.checked_sub(ALL_APPS_COLUMNS),
            Action::Down if i + ALL_APPS_COLUMNS < c.all_apps => Some(i + ALL_APPS_COLUMNS),
            // Partial last row: land on its last tile.
            Action::Down if (i / ALL_APPS_COLUMNS + 1) * ALL_APPS_COLUMNS < c.all_apps => {
                Some(c.all_apps - 1)
            }
            _ => None,
        };
        match next {
            Some(n) => {
                self.all_apps = n;
                vec![Effect::Moved]
            }
            None => vec![],
        }
    }
}
