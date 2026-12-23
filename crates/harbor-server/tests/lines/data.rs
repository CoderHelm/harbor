use harbor::app::Job;
use serde_json::json;

use super::{Walk, id};

pub async fn walk(w: &mut Walk) {
    w.does("addClub", &[], json!({ "name": "Tidewater Hill", "time_zone": "America/New_York", "currency": "USD", "country": "US" })).await;
    let text = "Member ID,First Name,Last Name,Membership Type,Start Date,Dues,Membership Status\n1,Ada,Moss,Swim,01/15/2030,$80.00,Active\n";
    let made = w.does("newImport", &[], json!({ "files": [{ "name": "members 05.csv", "size": text.len() }] })).await;
    let import = id(&made);
    w.app.files.put(&format!("imports/{import}/0"), text.as_bytes().to_vec()).await.unwrap();
    let job = import.parse().unwrap();
    assert_eq!(w.admin.post(&format!("/v1/imports/{import}/check"), json!({})).await.status, 202);
    w.app.run(Job::Check(job), None).await.unwrap();
    let mut recipe = w.admin.get(&format!("/v1/imports/{import}/mapping")).await.body["recipe"].clone();
    recipe["defaults"] = json!({ "club": "Tidewater Quay", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-quay");
    w.does("saveMapping", &[&import], recipe).await;
    w.app.run(Job::Check(job), None).await.unwrap();
    w.does("loadImport", &[&import], json!({})).await;
    let last = w.last().await;
    w.app.run(Job::Load(job), None).await.unwrap();
    w.look("the load of an import", last).await;
    w.does("startExport", &[], json!({})).await;
}
