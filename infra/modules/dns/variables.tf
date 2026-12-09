variable "zone" {
  description = "Zone DNS GoDaddy (ex. gitfacet.com)."
  type        = string
}

variable "records" {
  description = "Enregistrements à gérer, par clé stable : { name, type, data, ttl }."
  type = map(object({
    name = string
    type = string
    data = string
    ttl  = optional(number, 600)
  }))
  validation {
    condition     = alltrue([for r in values(var.records) : !(r.type == "CNAME" && r.name == "@")])
    error_message = "GoDaddy v3 refuse un CNAME à la racine de la zone (name = \"@\") : voir la décision D1 du plan directeur."
  }
  validation {
    condition     = alltrue([for r in values(var.records) : r.ttl >= 600 && r.ttl <= 86400])
    error_message = "GoDaddy v3 impose 600 <= ttl <= 86400."
  }
}
