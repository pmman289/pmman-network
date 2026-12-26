import packageJson from "../package.json";

/** The version shipped by the current frontend build. */
export const APP_VERSION =
  typeof __PMMAN_BUILD_VERSION__ === "string" && __PMMAN_BUILD_VERSION__
    ? __PMMAN_BUILD_VERSION__
    : packageJson.version;
