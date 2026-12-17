// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

pub trait Connection {}

pub trait List {
    type Item;
    type Error;
    type Connection: Connection;

    fn list(conn: &mut Self::Connection) -> Result<Vec<Self::Item>, Self::Error>;
}

pub trait GetByKey {
    type Item;
    type KeyType;
    type Error;
    type Connection: Connection;

    fn get_by_key(
        conn: &mut Self::Connection,
        primary_key: Self::KeyType,
    ) -> Result<Option<Self::Item>, Self::Error>;
}

pub trait ListAsync {
    type Item;
    type Error;
    type Connection: Connection;

    fn list(
        conn: &mut Self::Connection,
    ) -> impl std::future::Future<Output = Result<Vec<Self::Item>, Self::Error>>;
}

pub trait GetByKeyAsync {
    type Item;
    type KeyType;
    type Error;
    type Connection: Connection;

    fn get_by_key(
        conn: &mut Self::Connection,
        primary_key: Self::KeyType,
    ) -> impl std::future::Future<Output = Result<Option<Self::Item>, Self::Error>>;
}
