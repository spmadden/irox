IROX-XYZ
===========

*Module Description*

### No-STD support:

* Description

### Features:

* None

### Modules:

| Module | `[no_std]`? |  |
|--------|-------------|--| 

### Live reflection smoke test

Set `PGHOST`, `PGUSER`, and `PGDATABASE` for a test database with a readable
table. Set `PGPASSWORD`, `PGPORT`, and `PGSSLMODE` if the connection requires
them. The smoke test prints table data, so use a database with test data.

```sh
cargo test -p irox-postgres reflect_live_database -- --ignored
```

[no_std]: https://img.shields.io/badge/no__std-yes-green

[std]: https://img.shields.io/badge/feature-std-lightgrey
