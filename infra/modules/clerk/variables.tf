variable "env_name" {
  description = "Nom court de l'environnement (oss-demo, staging, production)."
  type        = string
}

variable "gateway_public_url" {
  description = "Adresse publique de la passerelle : audience (aud) du modèle de jeton Git."
  type        = string
}

variable "manage_instance_settings" {
  description = "Active les organisations sur l'instance. Une seule racine par instance Clerk."
  type        = bool
  default     = false
}

variable "jwt_template_name" {
  description = "Nom du modèle de jeton Git ; null = pas de modèle."
  type        = string
  default     = null
}

variable "e2e_tenants" {
  description = "Locataires de test : organisation et compte sans mot de passe, administrateur de l'organisation."
  type = map(object({
    organization = string
    email        = string
  }))
  default = {}
}
