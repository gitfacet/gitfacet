# Load-test environment: project gitfacet-stress and two ephemeral services. The OIDC service
# publishes only discovery, JWKS and /healthz. The gateway is enabled for one stress run at a time.
# No workflow ever runs tofu destroy.

locals {
  public_url  = "https://${var.gateway_subdomain}.up.railway.app"
  oidc_issuer = "https://${var.oidc_subdomain}.up.railway.app"
}

resource "railway_project" "this" {
  name                     = "gitfacet-stress"
  workspace_id             = var.workspace_id
  default_environment_name = "production"
  lifecycle {
    prevent_destroy = true
  }
}

resource "railway_service" "oidc" {
  environment_id = railway_project.this.default_environment_id
  name           = "oidc"
  source         = { image = { image = var.oidc_image } }
  deploy = {
    healthcheck_path    = "/healthz"
    healthcheck_timeout = 60
    limit_override      = { memory_bytes = 268435456, cpu = 0.5 }
    start_command       = "python3 -c 'import os,json;from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer;exec(\"class H(BaseHTTPRequestHandler):\\n def do_GET(self):\\n  p=self.path.split(\\\"?\\\",1)[0]\\n  if p==\\\"/healthz\\\": b=b\\\"ok\\\"; c=\\\"text/plain\\\"\\n  elif p==\\\"/.well-known/openid-configuration\\\": b=json.dumps({\\\"issuer\\\":os.environ[\\\"OIDC_ISSUER\\\"],\\\"jwks_uri\\\":os.environ[\\\"OIDC_ISSUER\\\"]+\\\"/jwks.json\\\"}).encode(); c=\\\"application/json\\\"\\n  elif p==\\\"/jwks.json\\\": b=os.environ[\\\"OIDC_JWKS_JSON\\\"].encode(); c=\\\"application/json\\\"\\n  else: self.send_response(404);self.end_headers();return\\n  self.send_response(200);self.send_header(\\\"Content-Type\\\",c);self.send_header(\\\"Content-Length\\\",str(len(b)));self.end_headers();self.wfile.write(b)\\n def log_message(self,*a): pass\") ;ThreadingHTTPServer((\"0.0.0.0\",int(os.environ.get(\"PORT\",\"8080\"))),H).serve_forever()'"
  }
  variables = {
    OIDC_ISSUER    = local.oidc_issuer
    OIDC_JWKS_JSON = var.oidc_jwks_json
    PORT           = "8080"
  }
  cdn                 = { enabled = false }
  wait_for_deployment = { timeout = "5m" }
  lifecycle {
    enabled = var.active
  }
}

resource "railway_service_domain" "oidc" {
  provider       = railwayc
  subdomain      = var.oidc_subdomain
  environment_id = railway_project.this.default_environment_id
  service_id     = railway_service.oidc.railway_id
  target_port    = 8080
  lifecycle {
    enabled = var.active
  }
}

resource "railway_service" "gateway" {
  environment_id = railway_project.this.default_environment_id
  name           = "gateway"
  source         = { image = { image = var.gateway_image } }
  deploy = {
    registry_credentials = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path     = "/ready"
    healthcheck_timeout  = 120
    restart_policy_type  = "ON_FAILURE"
    limit_override       = { memory_bytes = var.gateway_memory_bytes, cpu = var.gateway_vcpus }
  }
  variables = {
    IDENTITY_PROVIDER        = "oidc"
    OIDC_ISSUER              = local.oidc_issuer
    OIDC_AUDIENCES           = local.public_url
    PUBLIC_URL               = local.public_url
    GITHUB_REPO              = var.fixture_repo
    PORT                     = "8080"
    GITACL_PUSHES_PER_MINUTE = "600"
  }
  secret_variables         = { GITHUB_TOKEN = var.fixture_token }
  secret_variables_version = nonsensitive(sha256(var.fixture_token))
  cdn                      = { enabled = false }
  wait_for_deployment      = { timeout = "15m" }
  depends_on               = [railway_service.oidc, railway_service_domain.oidc]
  lifecycle {
    enabled = var.active
  }
}

resource "railway_service_domain" "gateway" {
  provider       = railwayc
  subdomain      = var.gateway_subdomain
  environment_id = railway_project.this.default_environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
  lifecycle {
    enabled = var.active
  }
}
