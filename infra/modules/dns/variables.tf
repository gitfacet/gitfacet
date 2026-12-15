variable "zone_id" {
  description = "Cloudflare zone identifier (32 hexadecimal characters)."
  type        = string
  validation {
    condition     = can(regex("^[0-9a-f]{32}$", var.zone_id))
    error_message = "zone_id must be a Cloudflare zone identifier (32 lowercase hexadecimal characters)."
  }
}

variable "zone" {
  description = "Zone name (e.g. gitfacet.com), used to send fully qualified record names."
  type        = string
}

variable "records" {
  description = <<-EOT
    Records to manage, keyed by a stable name: { name, type, data, ttl, proxied }.
    name is "@" for the zone apex, a label relative to the zone ("www", "_railway-verify.app")
    or a fully qualified name. ttl = 1 means automatic. proxied defaults to false (DNS only):
    Railway then issues and renews the TLS certificate itself, and git traffic avoids the
    100 MB request body limit of the Cloudflare Free proxy. priority is required for MX records
    and ignored for every other type.
  EOT
  type = map(object({
    name     = string
    type     = string
    data     = string
    ttl      = optional(number, 1)
    proxied  = optional(bool, false)
    priority = optional(number)
  }))
  validation {
    condition     = alltrue([for r in values(var.records) : !(r.proxied && !contains(["A", "AAAA", "CNAME"], r.type))])
    error_message = "Cloudflare only proxies A, AAAA and CNAME records: set proxied = false on the other types (TXT included)."
  }
  validation {
    condition     = alltrue([for r in values(var.records) : r.ttl == 1 || (r.ttl >= 60 && r.ttl <= 86400)])
    error_message = "Cloudflare requires ttl = 1 (automatic) or 60 <= ttl <= 86400."
  }
  validation {
    condition     = alltrue([for r in values(var.records) : r.type != "MX" || try(r.priority >= 0 && r.priority <= 65535, false)])
    error_message = "MX records need a priority between 0 and 65535."
  }
}
