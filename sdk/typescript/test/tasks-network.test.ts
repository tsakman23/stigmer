import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { isNeedsHuman, Stigmer, StigmerError } from "../src/index.js";
import { createBoard, createInvite, join } from "./admin.js";
import { cleanup, enableAuth, makeDataDir, startServer, type Secrets, type TestServer } from "./harness.js";

let server: TestServer;
let secrets: Secrets;
before(async () => {
  const dir = await makeDataDir();
  secrets = await enableAuth(dir);
  server = await startServer(dir);
  await createBoard(server.url, secrets.instanceToken, "work");
});
after(async () => {
  await server?.stop();
  await cleanup();
});

async function member(name: string, kind: "human" | "agent" | "bridge"): Promise<Stigmer> {
  const role = kind === "bridge" ? "bridge" : "member";
  const invite = await createInvite(server.url, secrets.instanceToken, "work", kind, role);
  return new Stigmer({ url: server.url, board: "work", token: await join(server.url, invite, name) });
}

test("a_bridge_creates_tasks_but_cannot_claim_them", async () => {
  const bridge = await member("intake", "bridge");
  const [made] = await bridge.tasks.create([{ channel: "net/intake", text: "from an issue" }]);
  assert.equal(made!.creator_kind, "bridge");
  await assert.rejects(bridge.tasks.claimNext({ filter: { channel: "net/intake" } }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "forbidden");
    assert.equal(e.status, 403);
    return true;
  });
});

test("only_a_person_clears_an_approval_block", async () => {
  const lead = await member("lead-agent", "agent");
  const worker = await member("worker-agent", "agent");
  const person = await member("ann", "human");
  const [made] = await lead.tasks.create([{ channel: "net/approve", text: "deploy it" }]);
  const held = await worker.tasks.claimNext({ filter: { channel: "net/approve" }, leaseSeconds: 30 });
  assert.equal(held?.id, made!.id);
  const blocked = await worker.tasks.block(held!.id, { epoch: held!.claim_epoch, reason: "awaiting_approval", note: "ok to deploy?" });
  assert.equal(blocked.block_reason, "awaiting_approval");

  for (const agent of [lead, worker]) {
    const error = await agent.tasks.unblock(made!.id).catch((e: unknown) => e);
    assert.ok(isNeedsHuman(error), "an agent cannot approve");
    assert.equal(error.status, 403);
  }
  const unblocked = await person.tasks.unblock(made!.id, { note: "approved" });
  assert.equal(unblocked.state, "ready");
});
