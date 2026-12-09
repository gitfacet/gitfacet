# État dans la base Postgres du projet Railway gitfacet-tfstate (infra/bootstrap/create-tfstate-db.sh).
# L'adresse vient de la variable d'environnement PG_CONN_STR, jamais d'un fichier.
terraform {
  required_version = ">= 1.11"
  backend "pg" {
    schema_name = "oss_demo"
  }
}
