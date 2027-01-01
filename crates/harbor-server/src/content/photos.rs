//! Photographs for the demo. All of them are CC0: free for anybody to publish and to change.

use uuid::Uuid;

pub struct Photo {
    /// The word for it in the demo.
    pub word: &'static str,
    pub file: &'static str,
    pub shows: &'static str,
    pub bytes: &'static [u8],
}

/// The id of each photograph is always the same, and no image that somebody adds gets one like it. So they are read
/// from the program wherever the demo's data is, and nobody has to store them.
const FIRST: u128 = 0x71de_0000_0000_8000_8000_0000_0000_0000;

pub fn all() -> impl Iterator<Item = (Uuid, &'static Photo)> {
    PHOTOS.iter().enumerate().map(|(n, photo)| (Uuid::from_u128(FIRST + n as u128), photo))
}

pub fn read(id: Uuid) -> Option<&'static [u8]> {
    all().find(|p| p.0 == id).map(|p| p.1.bytes)
}

/// One of them by its word, for the pages the demo shows a member.
pub(crate) fn named(word: &str) -> Option<&'static [u8]> {
    PHOTOS.iter().find(|p| p.word == word).map(|p| p.bytes)
}

/// Who took each one, and where it comes from, stands above it. The four of one gym, the yoga room and the mats are
/// each cut out of a picture of the whole room. The names on the flags and on one banner of the empty pool were painted over.
const PHOTOS: &[Photo] = &[
    // Chrissie Kremer, CC0, https://commons.wikimedia.org/?curid=59694164
    Photo { word: "pool", file: "lane-swimmer.jpg", shows: "A swimmer stretched out just under the water", bytes: include_bytes!("photos/pool.jpg") },
    // Gary Todd, CC0, https://commons.wikimedia.org/?curid=97076260
    Photo {
        word: "hall",
        file: "indoor-pool.jpg",
        shows: "People swimming in a bright indoor pool with marked lanes",
        bytes: include_bytes!("photos/hall.jpg"),
    },
    // Jeremy Hess, CC0, https://commons.wikimedia.org/?curid=36589267
    Photo { word: "studio", file: "morning-yoga.jpg", shows: "A yoga class on mats in a wood lined room", bytes: include_bytes!("photos/studio.jpg") },
    // Wil Seaman, CC0, https://commons.wikimedia.org/?curid=62083525
    Photo { word: "courts", file: "blue-courts.jpg", shows: "A row of blue tennis courts with white benches", bytes: include_bytes!("photos/courts.jpg") },
    // Dimitrios Savva and Jarod Guest, CC0, https://polyhaven.com/a/crossfit_gym
    Photo { word: "gym", file: "gym-floor.jpg", shows: "A gym with shelves of dumbbells and kettlebells", bytes: include_bytes!("photos/gym.jpg") },
    // Chris Chondrogiannis, CC0, https://commons.wikimedia.org/?curid=61857681
    Photo { word: "court_photo", file: "court-three.jpg", shows: "The corner of an empty tennis court", bytes: include_bytes!("photos/court.jpg") },
    // Jan Laugesen, CC0, https://commons.wikimedia.org/?curid=61744166
    Photo { word: "lockers", file: "changing-room.jpg", shows: "Numbered metal lockers and a bench", bytes: include_bytes!("photos/lockers.jpg") },
    // Dimitrios Savva and Jarod Guest, CC0, https://polyhaven.com/a/crossfit_gym
    Photo { word: "weights", file: "kettlebells.jpg", shows: "Kettlebells on a shelf against a brick wall", bytes: include_bytes!("photos/weights.jpg") },
    // Dimitrios Savva and Jarod Guest, CC0, https://polyhaven.com/a/crossfit_gym
    Photo {
        word: "rowers",
        file: "rowing-machines.jpg",
        shows: "Rowing machines and exercise bikes in the corner of a gym",
        bytes: include_bytes!("photos/rowers.jpg"),
    },
    // Artem Verbo, CC0, https://commons.wikimedia.org/?curid=59695286
    Photo { word: "water", file: "empty-lanes.jpg", shows: "An empty indoor pool, seen from the water", bytes: include_bytes!("photos/water.jpg") },
    // Dimitrios Savva and Jarod Guest, CC0, https://polyhaven.com/a/crossfit_gym
    Photo { word: "bikes", file: "exercise-bikes.jpg", shows: "Exercise bikes and rowing machines beside a window", bytes: include_bytes!("photos/bikes.jpg") },
    // Sergej Majboroda, CC0, https://polyhaven.com/a/yoga_room
    Photo {
        word: "yoga",
        file: "yoga-room.jpg",
        shows: "A bright yoga room with a wooden floor, a wall of wooden slats and a plant",
        bytes: include_bytes!("photos/yoga.jpg"),
    },
    // Sergej Majboroda, CC0, https://polyhaven.com/a/wrestling_gym
    Photo { word: "mats", file: "mat-room.jpg", shows: "Blue and yellow mats in front of wall bars", bytes: include_bytes!("photos/mats.jpg") },
];
