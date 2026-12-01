// Secrets and server answers shared by the tests. The secrets are made up and distinctive, so a
// leak search cannot match anything by accident.

export const TOKEN = "stg1_0123456789abcdef_TOPSECRETTOKENVALUE";
export const NEW_TOKEN = "stg1_fedcba9876543210_FRESHJOINTOKENVALUE";
export const INVITE = "stgi1_0011223344556677_INVITESECRETVALUE";
export const CSRF = "csrf-first";

export const WHOAMI_LOCAL = { principal: "anonymous", kind: "agent", board: null, role: "admin", instance_admin: false, mode: "local" };
export const SESSION_ALICE = {
  principal: "alice",
  kind: "human",
  role: "member",
  scope: { board: "main" },
  csrf: CSRF,
  expires_at_ms: 1_900_000_000_000,
};
export const WHOAMI_ALICE = { principal: "alice", kind: "human", board: "main", role: "member", instance_admin: false, mode: "network" };
export const JOINED = { token: NEW_TOKEN, board: "main", role: "member", kind: "human", expires_at_ms: 1_900_000_000_000 };

/**
 * Assertions on secrets go through these, as booleans, so a failing test reports where it looked
 * and never prints the secret itself.
 */
export const holdsSecret = (value: string | null | undefined, secret: string): boolean => (value ?? "").includes(secret);
export const isSecret = (value: string | null | undefined, secret: string): boolean => value === secret;
