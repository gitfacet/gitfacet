# State stored in the Postgres database of Railway project gitfacet-tfstate (infra/bootstrap/create-tfstate-db.sh).
# Connection string comes from the PG_CONN_STR environment variable, never from a file.
#
# Schema "site" on purpose: this root takes over the state of the former landing root
# (infra/envs/site, deleted in a45dc8fa without destroying anything). Resource addresses are kept
# identical so the existing apex record is updated in place, with no import and no recreation.
terraform {
  required_version = ">= 1.11"
  backend "pg" {
    schema_name = "site"
  }
}
