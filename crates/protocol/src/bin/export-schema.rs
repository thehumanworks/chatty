//! Write a fresh copy of the public JSON Schemas for review.

use chatty_protocol::{ChannelHead, Delivery, HandlerResult, Reply, Request};
use schemars::schema_for;
use std::{fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/v1");
    fs::create_dir_all(&dir)?;
    for (file, schema) in [
        ("request.schema.json", schema_for!(Request)),
        ("reply.schema.json", schema_for!(Reply)),
        ("channel-head.schema.json", schema_for!(ChannelHead)),
        ("delivery.schema.json", schema_for!(Delivery)),
        ("handler-result.schema.json", schema_for!(HandlerResult)),
    ] {
        fs::write(
            dir.join(file),
            serde_json::to_string_pretty(&schema)? + "\n",
        )?;
    }
    Ok(())
}
