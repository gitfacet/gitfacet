import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  devIndicators: false,
  // La page du jeton Git ne doit être gardée ni par le navigateur ni par un intermédiaire.
  async headers() {
    return [{ source: "/git-token", headers: [{ key: "Cache-Control", value: "no-store, private" }] }];
  },
};

export default nextConfig;
