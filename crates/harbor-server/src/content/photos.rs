//! Photographs for the demo. All of them are CC0: free for anybody to publish and to change.

pub struct Photo {
    /// The word for it in the demo.
    pub word: &'static str,
    pub file: &'static str,
    pub shows: &'static str,
    pub bytes: &'static [u8],
}

/// Who took each one, and where it comes from, stands above it.
pub const PHOTOS: &[Photo] = &[
    // Chrissie Kremer, CC0, https://commons.wikimedia.org/?curid=59694164
    Photo { word: "pool", file: "lane-swimmer.jpg", shows: "A swimmer stretched out just under the water", bytes: include_bytes!("photos/pool.jpg") },
    // Marco Sartori, CC0, https://commons.wikimedia.org/?curid=59817288
    Photo { word: "dive", file: "lane-five.jpg", shows: "A swimmer diving in from the end of lane five", bytes: include_bytes!("photos/dive.jpg") },
    // Jeremy Hess, CC0, https://commons.wikimedia.org/?curid=36589267
    Photo { word: "studio", file: "morning-yoga.jpg", shows: "A yoga class on mats in a wood lined room", bytes: include_bytes!("photos/studio.jpg") },
    // Amy Skyer, CC0, https://commons.wikimedia.org/?curid=61709183
    Photo { word: "dusk", file: "evening-swim.jpg", shows: "Two people standing in the sea at sunset", bytes: include_bytes!("photos/dusk.jpg") },
    // Nathan McBride, CC0, https://commons.wikimedia.org/?curid=62190012
    Photo { word: "morning", file: "open-water.jpg", shows: "A swimmer and a boat on calm open water", bytes: include_bytes!("photos/morning.jpg") },
    // Chris Chondrogiannis, CC0, https://stocksnap.io/photo/tennis-court-T4LLIX5GEX
    Photo { word: "court_photo", file: "court-three.jpg", shows: "The corner of an empty tennis court", bytes: include_bytes!("photos/court.jpg") },
    // Humphrey Muleba, CC0, https://stocksnap.io/photo/gym-interior-LNCLN1NE6K
    Photo { word: "gym", file: "gym-floor.jpg", shows: "A gym floor with a barbell rack and exercise bikes", bytes: include_bytes!("photos/gym.jpg") },
];
