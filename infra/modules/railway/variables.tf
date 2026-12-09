variable "environment_id" {
  description = "Environnement Railway cible."
  type        = string
}

variable "gateway_image" {
  description = "Image de la passerelle, de préférence par empreinte (ghcr.io/eltonio450/gitfacet-gateway-saas@sha256:…)."
  type        = string
}

variable "web_image" {
  description = "Image du site, construite depuis web/Dockerfile (ghcr.io/eltonio450/gitfacet-web@sha256:…)."
  type        = string
}

variable "ghcr_pull_username" {
  description = "Compte GitHub propriétaire du jeton de tirage des images privées."
  type        = string
}

variable "ghcr_pull_token" {
  description = "Jeton classique read:packages pour tirer les images privées."
  type        = string
  sensitive   = true
}

variable "web_domain" {
  description = "Domaine personnalisé du site."
  type        = string
}

variable "gateway_domain" {
  description = "Domaine personnalisé de la passerelle."
  type        = string
}

variable "gateway_variables" {
  description = "Variables visibles de la passerelle."
  type        = map(string)
  default     = {}
}

variable "web_variables" {
  description = "Variables visibles du site."
  type        = map(string)
  default     = {}
}

variable "gateway_secret_variables" {
  description = "Variables secrètes de la passerelle (jamais écrites dans l'état)."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "web_secret_variables" {
  description = "Variables secrètes du site (jamais écrites dans l'état)."
  type        = map(string)
  default     = {}
  sensitive   = true
}

variable "secrets_version" {
  description = "À changer pour renvoyer les variables secrètes à Railway."
  type        = string
  default     = "1"
}

variable "web_migrate_command" {
  description = "Commande avant déploiement du site : migrations Postgres par web/db/migrate.mjs, embarqué dans l'image construite depuis web/Dockerfile."
  type        = list(string)
  default     = ["node db/migrate.mjs"]
}

variable "josh_pool_max_workers" {
  description = "Nombre de processus josh-proxy."
  type        = number
  default     = 4
}

variable "josh_cache_size_mb" {
  description = "Taille du volume de cache josh, en Mo."
  type        = number
  default     = 20000
}
