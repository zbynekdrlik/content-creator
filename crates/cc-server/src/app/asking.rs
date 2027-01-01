use std::time::Duration;

use super::App;

impl App {
    /// From now on the services are asked again for every result that is not known.
    pub const fn begin_asking(&self, _least: Duration) {}
}
