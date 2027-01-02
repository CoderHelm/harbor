//! What only the provider knows after the database and the files of a server were put back together.

use anyhow::Result;
use harbor_proof::restored::Beside;
use harbor_proof::world::World;

/// The files are as old as the database and agree with it, and nobody said that they were put back.
#[tokio::test]
async fn files_that_are_as_old_as_the_database_on_a_disk_hide_nothing() -> Result<()> {
    let mut w = World::with_april_since_the_copy(3).await?;
    w.is_put_back_beside(Beside::AsOld).await?;
    w.harbor_charges_nobody(1).await?;
    w.a_person_is_told().await
}
