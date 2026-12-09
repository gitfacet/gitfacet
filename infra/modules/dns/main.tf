# Enregistrements DNS par l'API GoDaddy v3 (jeton Bearer), au moyen du fournisseur REST
# générique : l'API ne permet pas de lire un enregistrement par identifiant, la lecture passe
# donc par la liste filtrée (read_search). Le bloc provider est dans la racine.
resource "restapi_object" "record" {
  provider     = restapi.godaddy
  for_each     = var.records
  path         = "/zones/${var.zone}/dns-records"
  id_attribute = "recordId"
  data = jsonencode({
    name = each.value.name
    type = each.value.type
    data = each.value.data
    ttl  = each.value.ttl
  })
  read_path = "/zones/${var.zone}/dns-records"
  read_search = {
    search_key   = "recordId"
    search_value = "{id}"
    results_key  = "items"
    query_string = "type=${each.value.type}&name=${urlencode(each.value.name)}&pageSize=100"
  }
  update_method           = "PUT"
  update_path             = "/zones/${var.zone}/dns-records/{id}"
  destroy_method          = "DELETE"
  destroy_path            = "/zones/${var.zone}/dns-records/{id}"
  ignore_server_additions = true
}
