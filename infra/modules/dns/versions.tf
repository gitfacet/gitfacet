terraform {
  required_version = ">= 1.11"
  required_providers {
    restapi = {
      source                = "Mastercard/restapi"
      version               = "~> 3.0.0"
      configuration_aliases = [restapi.godaddy]
    }
  }
}
