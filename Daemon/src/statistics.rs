use serde::Serialize;

#[derive(Clone, Default, Serialize)]
pub struct TrafficStatistics {
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub session_received_bytes: u64,
    pub session_sent_bytes: u64,
}
#[derive(Default)]
pub struct TrafficCounter {
    totals: TrafficStatistics,
    previous: Option<(String, u32, u32)>,
}
impl TrafficCounter {
    pub fn sample(&mut self, interface: Option<&str>) -> TrafficStatistics {
        let Some(name) = interface else {
            self.previous = None;
            return self.totals.clone();
        };
        if let Some((received, sent)) = read(name) {
            self.observe(name, received, sent);
        }
        self.totals.clone()
    }
    fn observe(&mut self, name: &str, received: u32, sent: u32) {
        if let Some((old, r, s)) = &self.previous {
            if old == name {
                let dr = received.wrapping_sub(*r) as u64;
                let ds = sent.wrapping_sub(*s) as u64;
                self.totals.received_bytes = self.totals.received_bytes.saturating_add(dr);
                self.totals.sent_bytes = self.totals.sent_bytes.saturating_add(ds);
                self.totals.session_received_bytes =
                    self.totals.session_received_bytes.saturating_add(dr);
                self.totals.session_sent_bytes = self.totals.session_sent_bytes.saturating_add(ds);
            } else {
                self.totals.session_received_bytes = 0;
                self.totals.session_sent_bytes = 0;
            }
        } else {
            self.totals.session_received_bytes = 0;
            self.totals.session_sent_bytes = 0;
        }
        self.previous = Some((name.into(), received, sent));
    }
}
fn read(name: &str) -> Option<(u32, u32)> {
    let mut addresses = std::ptr::null_mut();
    unsafe {
        if libc::getifaddrs(&mut addresses) != 0 {
            return None;
        }
        let mut cursor = addresses;
        let mut result = None;
        while !cursor.is_null() {
            let a = &*cursor;
            if !a.ifa_addr.is_null()
                && (*a.ifa_addr).sa_family as i32 == libc::AF_LINK
                && !a.ifa_data.is_null()
                && std::ffi::CStr::from_ptr(a.ifa_name).to_bytes() == name.as_bytes()
            {
                let data = &*(a.ifa_data as *const libc::if_data);
                result = Some((data.ifi_ibytes, data.ifi_obytes));
                break;
            }
            cursor = a.ifa_next;
        }
        libc::freeifaddrs(addresses);
        result
    }
}
#[cfg(test)]
#[path = "statistics_tests.rs"]
mod tests;
