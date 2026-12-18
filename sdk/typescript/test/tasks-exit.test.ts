// The M3 exit test's SDK leg (design section 9): a lead creates dependent tasks with
// client.tasks.create and two workers using runTask, side by side against a real stigmerd, claim
// them in dependency order; each task runs once.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { setTimeout as pause } from "node:timers/promises";

import { runTask, Stigmer, type Task } from "../src/index.js";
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

test("a_lead_s_plan_is_worked_by_two_runtask_workers_in_dependency_order", async () => {
  const lead = as("lead");
  const [a, b, c, d] = await lead.tasks.create([
    { key: "a", channel: "exit", text: "Lay the foundation" },
    { key: "b", channel: "exit", text: "Raise the walls", needs: ["a"] },
    { key: "c", channel: "exit/roof", text: "Frame the roof", needs: ["a"] },
    { key: "d", channel: "exit", text: "Paint", needs: ["b", "c"] },
  ]);
  assert.deepEqual([a, b, c, d].map((t) => t!.state), ["ready", "waiting", "waiting", "waiting"]);
  const ids = [a, b, c, d].map((t) => t!.id);

  // What the handlers saw, in the order it happened.
  const log: string[] = [];
  const handled: string[] = [];
  const allDone = async () => (await lead.tasks.list({ channel: "exit" })).every((t) => t.state === "done");
  const worker = async (name: string) => {
    const client = as(name);
    const deadline = Date.now() + 60_000;
    while (!(await allDone())) {
      assert.ok(Date.now() < deadline, `${name} never finished`);
      const result = await runTask(client, { channel: "exit" }, async (task: Task) => {
        log.push(`start ${task.id}`);
        await pause(100); // the work: long enough for b and c to overlap
        log.push(`end ${task.id}`);
      }, { leaseSeconds: 30, waitSeconds: 1 });
      if (result.outcome === "completed") handled.push(result.task!.id);
      else assert.equal(result.outcome, "none");
    }
  };
  await Promise.all([worker("w1"), worker("w2")]);

  assert.deepEqual([...handled].sort(), [...ids].sort(), "each task completed exactly once");
  const at = (line: string) => {
    assert.equal(log.filter((l) => l === line).length, 1, line);
    return log.indexOf(line);
  };
  const [ia, ib, ic, id] = ids as [string, string, string, string];
  assert.ok(at(`end ${ia}`) < at(`start ${ib}`) && at(`end ${ia}`) < at(`start ${ic}`), log.join("\n"));
  assert.ok(at(`end ${ib}`) < at(`start ${id}`) && at(`end ${ic}`) < at(`start ${id}`), log.join("\n"));

  // The log agrees: one claim and one completion per task, each claim after its dependencies.
  const { events } = await lead.events({ timeoutS: 0 });
  const seq = (kind: string, task: string) => {
    const found = events.filter((e) => e.kind === kind && e.message_id === task);
    assert.equal(found.length, 1, `${kind} ${task}`);
    return found[0]!.seq;
  };
  for (const task of ids) {
    seq("task.claimed", task);
    seq("task.completed", task);
  }
  assert.ok(seq("task.completed", ia) < seq("task.claimed", ib) && seq("task.completed", ia) < seq("task.claimed", ic));
  assert.ok(seq("task.completed", ib) < seq("task.claimed", id) && seq("task.completed", ic) < seq("task.claimed", id));
});
