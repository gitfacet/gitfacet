// Ebauche de passerelle Git : exige un jeton d'identite comme mot de passe HTTP (Basic),
// le passe au verificateur de reference, puis sert le depot avec `git http-backend`.
// Elle montre le parcours « git en ligne de commande » de bout en bout ; pas de filtrage.

import http from 'node:http';
import { spawn } from 'node:child_process';
import { execFileSync } from 'node:child_process';

const httpBackend = `${execFileSync('git', ['--exec-path']).toString().trim()}/git-http-backend`;

export async function startGatewayStub({ verifier, projectRoot }) {
  const server = http.createServer(async (req, res) => {
    const deny = (why) => {
      res.writeHead(401, { 'www-authenticate': 'Basic realm="git-acl"', 'content-type': 'text/plain' });
      res.end(`refuse: ${why}\n`);
    };
    const auth = req.headers.authorization ?? '';
    if (!auth.startsWith('Basic ')) return deny('identifiants absents');
    const decoded = Buffer.from(auth.slice(6), 'base64').toString();
    const token = decoded.slice(decoded.indexOf(':') + 1); // le nom d'utilisateur est ignore
    let who;
    try {
      who = await verifier.verify(token);
    } catch (e) {
      return deny(e.code ?? 'erreur');
    }

    const url = new URL(req.url, 'http://stub');
    const child = spawn(httpBackend, [], {
      env: {
        GIT_PROJECT_ROOT: projectRoot,
        GIT_HTTP_EXPORT_ALL: '1',
        PATH_INFO: url.pathname,
        QUERY_STRING: url.search.slice(1),
        REQUEST_METHOD: req.method,
        CONTENT_TYPE: req.headers['content-type'] ?? '',
        HTTP_CONTENT_ENCODING: req.headers['content-encoding'] ?? '',
        GIT_PROTOCOL: req.headers['git-protocol'] ?? '',
        REMOTE_USER: who.login,
        PATH: process.env.PATH,
      },
    });
    req.pipe(child.stdin);
    let head = Buffer.alloc(0);
    let headersSent = false;
    child.stdout.on('data', (chunk) => {
      if (headersSent) return res.write(chunk);
      head = Buffer.concat([head, chunk]);
      const end = head.indexOf('\r\n\r\n');
      if (end < 0) return;
      let status = 200;
      const headers = {};
      for (const line of head.subarray(0, end).toString().split('\r\n')) {
        const i = line.indexOf(':');
        const k = line.slice(0, i).trim().toLowerCase();
        const v = line.slice(i + 1).trim();
        if (k === 'status') status = parseInt(v, 10);
        else headers[k] = v;
      }
      res.writeHead(status, headers);
      headersSent = true;
      res.write(head.subarray(end + 4));
    });
    child.on('close', () => res.end());
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}
