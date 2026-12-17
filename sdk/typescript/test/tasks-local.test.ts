import assert from "node:assert/strict";
import { after, before, test } from "node:test";

import { isStaleClaim, isWrongState, runTask, Stigmer, type Task } from "../src/index.js";
import { cleanup, startServer, type TestServer } from "./harness.js";

let server: TestServer;
before(async () => {
  server = await startServer();
});
after(async () => {
  await server?.stop();
  await cleanup();
});

const as = (name: string) => new Stigmer({ url: server.url, as: name });

test("a_lead_creates_dependent_tasks_and_a_worker_runs_them_in_order", async () => {
  const lead = as("lead");
  const created = await lead.tasks.create([
    { key: "schema", channel: "loc/plan", text: "Draft the schema", labels: { area: "db" } },
    { key: "api", channel: "loc/plan", text: "Build the API", needs: ["schema"] },
    { channel: "loc/plan/docs", text: "Write the docs", needs: ["api"] },
  ]);
  assert.deepEqual(created.map((t) => t.state), ["ready", "waiting", "waiting"]);
  assert.deepEqual(created[1]!.depends_on, [created[0]!.id]);
  assert.deepEqual(created[0]!.labels, [{ key: "area", value: "db" }]);
  assert.equal(created[0]!.creator, "lead");

  const worker = as("worker");
  const briefs: string[] = [];
  for (let i = 0; i < 3; i++) {
    const result = await runTask(worker, { channel: "loc/plan" }, async (task: Task, ctx) => {
      assert.equal(task.claimed_by, "worker");
      assert.equal(ctx.epoch, task.claim_epoch);
      briefs.push((await worker.readThread(task.id)).root.text);
    }, { leaseSeconds: 30 });
    assert.equal(result.outcome, "completed");
  }
  assert.deepEqual(briefs, ["Draft the schema", "Build the API", "Write the docs"]);
  assert.deepEqual((await lead.tasks.list({ channel: "loc/plan" })).map((t) => t.state), ["done", "done", "done"]);
  assert.equal((await runTask(worker, { channel: "loc/plan" }, () => assert.fail("no task left"))).outcome, "none");
});

test("an_old_epoch_after_another_worker_claimed_is_a_stale_claim", async () => {
  const [made] = await as("lead").tasks.create([{ channel: "loc/stale", text: "contested" }]);
  const first = await as("w1").tasks.claimNext({ filter: { channel: "loc/stale" } });
  assert.equal(first?.id, made!.id);
  await as("w1").tasks.release(first!.id, { epoch: first!.claim_epoch, note: "giving it back" });
  const second = await as("w2").tasks.claimNext({ filter: { channel: "loc/stale" }, leaseSeconds: 60 });
  assert.equal(second?.claim_epoch, first!.claim_epoch + 1);
  const error = await as("w1").tasks.complete(first!.id, { epoch: first!.claim_epoch }).catch((e: unknown) => e);
  assert.ok(isStaleClaim(error), "the old epoch is refused");
  assert.equal(error.status, 409);
  const done = await as("w2").tasks.complete(second!.id, { epoch: second!.claim_epoch, note: "finished" });
  assert.equal(done.state, "done");
  const again = await as("w2").tasks.complete(second!.id, { epoch: second!.claim_epoch });
  assert.equal(again.state, "done", "a repeated complete is a replay");
  const thread = await as("lead").readThread(made!.id);
  assert.deepEqual(thread.replies.map((m) => m.text), ["giving it back", "finished"]);
});

test("wrong_state_and_settled_runs_on_a_real_server", async () => {
  const [made] = await as("lead").tasks.create([{ channel: "loc/block", text: "needs an answer" }]);
  assert.ok(isWrongState(await as("lead").tasks.unblock(made!.id).catch((e: unknown) => e)), "a ready task cannot be unblocked");
  const result = await runTask(as("worker"), { channel: "loc/block" }, async (_t, ctx) => {
    await ctx.block("needs_input", "which region?");
  }, { leaseSeconds: 30 });
  assert.equal(result.outcome, "settled");
  const blocked = await as("lead").tasks.get(made!.id);
  assert.equal(blocked.state, "blocked");
  assert.equal(blocked.block_reason, "needs_input");
  assert.equal((await as("lead").tasks.unblock(made!.id, { note: "eu-west" })).state, "ready");

  // The handler fails the task itself; runTask's complete is then refused and it reports settled.
  // (A handler that completes its own task sees "completed": the server replays a repeated complete.)
  const own = await runTask(as("worker"), { channel: "loc/block" }, async (task, ctx) => {
    await as("worker").tasks.fail(task.id, { epoch: ctx.epoch, note: "cannot reach eu-west" });
  });
  assert.equal(own.outcome, "settled");
  assert.equal((await as("lead").tasks.get(made!.id)).state, "failed");
});

test("a_waiting_claim_is_woken_by_a_new_task", async () => {
  const worker = as("worker");
  const waiting = worker.tasks.claimNext({ filter: { channel: "loc/wake" }, waitSeconds: 30 });
  // The claim's wait takes the head before it scans, so a task created at any point after the
  // request was sent wakes it.
  const [made] = await as("lead").tasks.create([{ channel: "loc/wake", text: "wake up" }]);
  const got = await waiting;
  assert.equal(got?.id, made!.id);
  assert.equal(got?.state, "claimed");
});
