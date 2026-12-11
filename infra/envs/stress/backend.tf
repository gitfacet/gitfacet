# State stored in the Postgres database of Railway project gitfacet-tfstate (infra/bootstrap/create-tfstate-db.sh),
# in its own schema: this root can only read and write the stress state.
# Connection string comes from the PG_CONN_STR environment variable, never from a file.
terraform {
  required_version = ">= 1.11"
  backend "pg" {
    schema_name = "stress"
  }
}
