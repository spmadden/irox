// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_postgres::connection::{config_from_env, DbConnBuilder};
use irox_postgres::{
    PostgresGetByPrimaryKey, PostgresImplFindBy, PostgresImplUpdate, PostgresList,
};

#[derive(
    Debug, Clone, PostgresList, PostgresImplUpdate, PostgresImplFindBy, PostgresGetByPrimaryKey,
)]
#[table_name = "test"]
pub struct TestStruct {
    #[auto_pk]
    pub id: i32,

    pub enumeration: Option<String>,
}

#[tokio::test]
#[ignore]
pub async fn test() -> Result<(), irox_postgres::error::Error> {
    let (mut conn, connection) = DbConnBuilder::default()
        .try_load_environments()?
        // .with_identity_cert_env()?
        .build_and_connect(config_from_env())
        .await?;
    let handl = tokio::spawn(connection);

    let res = TestStruct::list(&mut conn).await?;
    println!("{:#?}", res);

    drop(conn);
    handl.await.unwrap()?;
    Ok(())
}
