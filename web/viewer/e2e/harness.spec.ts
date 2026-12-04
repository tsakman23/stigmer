// The harness's own guarantees: a server that never starts properly leaves no process and no
// data directory behind.
import { existsSync } from "node:fs";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { expect, Server, test } from "./harness";

/** True while a process with this id exists. */
function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

test("a server that never prints its listening line is killed and its data directory removed", async () => {
  const dir = await mkdtemp(join(tmpdir(), "stigmer-viewer-e2e-fake-"));
  try {
    // Stands in for stigmerd: notes its process id and data directory, then stays up, silent.
    const fake = join(dir, "silent-server");
    await writeFile(fake, '#!/bin/sh\necho $$ > "$(dirname "$0")/pid"\necho "$5" > "$(dirname "$0")/data"\nexec sleep 300\n');
    await chmod(fake, 0o755);

    await expect(Server.start("local", [], { bin: fake, startTimeoutMs: 1_000 })).rejects.toThrow("no listening line");
    const pid = Number((await readFile(join(dir, "pid"), "utf8")).trim());
    const data = (await readFile(join(dir, "data"), "utf8")).trim();
    expect(pid).toBeGreaterThan(0);
    expect(alive(pid), "the silent server is still running").toBe(false);
    expect(existsSync(dirname(data)), "its temporary directory is still there").toBe(false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("a server that exits at once is reported, and its data directory removed", async () => {
  const dir = await mkdtemp(join(tmpdir(), "stigmer-viewer-e2e-fake-"));
  try {
    const fake = join(dir, "failing-server");
    await writeFile(fake, '#!/bin/sh\necho "$5" > "$(dirname "$0")/data"\nexit 3\n');
    await chmod(fake, 0o755);
    await expect(Server.start("local", [], { bin: fake })).rejects.toThrow("exited early with code 3");
    const data = (await readFile(join(dir, "data"), "utf8")).trim();
    expect(existsSync(dirname(data)), "its temporary directory is still there").toBe(false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
