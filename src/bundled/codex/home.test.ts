import { describe, expect, it } from "vitest";

import {
  adoptThread,
  type HomeFiles,
  join,
  signIn,
  syncSignIn,
  syncSettings,
  usesKeyring,
} from "./home";

const encode = (s: string) => new TextEncoder().encode(s);
const decode = (b: Uint8Array) => new TextDecoder().decode(b);

/** An in-memory host: files by path, with times. */
function fakeFiles() {
  const store = new Map<string, { bytes: Uint8Array; mtimeMs: number }>();
  let clock = 1_000;
  const put = (path: string, text: string, mtimeMs = ++clock) =>
    store.set(path, { bytes: encode(text), mtimeMs });
  const text = (path: string) => {
    const file = store.get(path);
    return file && decode(file.bytes);
  };
  const files: HomeFiles = {
    stat: async (path) => {
      const file = store.get(path);
      return file ? { size: file.bytes.length, mtimeMs: file.mtimeMs } : null;
    },
    readFile: async (path) => {
      const file = store.get(path);
      if (!file) throw new Error("No such file");
      return file.bytes;
    },
    writeFile: async (path, bytes) => {
      store.set(path, { bytes, mtimeMs: ++clock });
    },
    copyFile: async (from, to, options = {}) => {
      const file = store.get(from);
      if (!file) throw new Error("No such file");
      if (options.noClobber && store.has(to)) return false;
      let bytes = file.bytes;
      if (options.ensureTrailingNewline && bytes.at(-1) !== 0x0a)
        bytes = encode(`${decode(bytes)}\n`);
      store.set(to, {
        bytes,
        mtimeMs: options.keepMtime ? file.mtimeMs : ++clock,
      });
      return true;
    },
    remove: async (path) => {
      store.delete(path);
    },
    deletePrivate: async (path) => {
      for (const key of [...store.keys()])
        if (key === path || key.startsWith(`${path}/`)) store.delete(key);
    },
    listFiles: async (dir, { suffix }) =>
      [...store.keys()]
        .filter((p) => p.startsWith(`${dir}/`) && p.endsWith(suffix))
        .map((path) => ({ path })),
  };
  return { files, store, put, text, tick: () => ++clock };
}

const HOME = "/data/codex-home";
const SHARED = "/user/.codex";
const ours = `${HOME}/auth.json`;
const theirs = `${SHARED}/auth.json`;

describe("join", () => {
  it("keeps the separator the base uses", () => {
    expect(join("C:\\Users\\a\\", "x", "y")).toBe("C:\\Users\\a\\x\\y");
    expect(join("/a/", "b")).toBe("/a/b");
  });
});

describe("adoptThread", () => {
  const rollout = `${SHARED}/sessions/2026/11/30/rollout-1-abc.jsonl`;

  it("copies the rollout with its time and a finished last line", async () => {
    const fs = fakeFiles();
    fs.put(rollout, '{"a":1}', 42);
    const copies = await adoptThread(fs.files, HOME, SHARED, "abc");
    const copy = `${HOME}/sessions/2026/11/30/rollout-1-abc.jsonl`;
    expect(copies).toEqual([copy]);
    expect(fs.text(copy)).toBe('{"a":1}\n');
    expect(fs.store.get(copy)?.mtimeMs).toBe(42);
  });

  it("never replaces a copy Buzz already continued", async () => {
    const fs = fakeFiles();
    fs.put(rollout, "new\n");
    const copy = `${HOME}/sessions/2026/11/30/rollout-1-abc.jsonl`;
    fs.put(copy, "continued\n");
    expect(await adoptThread(fs.files, HOME, SHARED, "abc")).toEqual([]);
    expect(fs.text(copy)).toBe("continued\n");
  });

  it("skips files outside the dated layout and refuses a bad id", async () => {
    const fs = fakeFiles();
    fs.put(`${SHARED}/sessions/x/rollout-1-abc.jsonl`, "x\n");
    fs.put(`${SHARED}/sessions/2026/11/30/other-abc.jsonl`, "x\n");
    expect(await adoptThread(fs.files, HOME, SHARED, "abc")).toEqual([]);
    await expect(adoptThread(fs.files, HOME, SHARED, "../x")).rejects.toThrow(
      "Invalid thread",
    );
  });
});

describe("syncSignIn", () => {
  it("copies the shared sign-in in and records its time", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "shared", 10);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(ours)).toBe("shared");
    expect(fs.text(`${HOME}/.synced`)).toBe("10\n");
  });

  it("leaves an agreeing copy alone, so a running Codex keeps reading it", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "shared", 10);
    await syncSignIn(fs.files, HOME, SHARED);
    const before = fs.store.get(ours);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.store.get(ours)).toBe(before);
  });

  it("hands a refreshed sign-in back before copying in", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "old", 10);
    await syncSignIn(fs.files, HOME, SHARED);
    fs.put(ours, "refreshed", 20);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(theirs)).toBe("refreshed");
    expect(fs.store.get(theirs)?.mtimeMs).toBe(20);
    expect(fs.text(ours)).toBe("refreshed");
    expect(fs.text(`${HOME}/.synced`)).toBe("20\n");
  });

  it("hands back a sign-in when no time was recorded", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "old", 10);
    fs.put(ours, "mine", 15);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(theirs)).toBe("mine");
  });

  it("lets a newer shared sign-in win", async () => {
    const fs = fakeFiles();
    fs.put(ours, "mine", 15);
    fs.put(theirs, "newer", 30);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(theirs)).toBe("newer");
    expect(fs.text(ours)).toBe("newer");
    expect(fs.text(`${HOME}/.synced`)).toBe("30\n");
  });

  it("hands back a sign-in the shared home lacks", async () => {
    const fs = fakeFiles();
    fs.put(ours, "mine", 15);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(theirs)).toBe("mine");
  });

  it("follows a sign-out without bringing the old sign-in back", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "shared", 10);
    await syncSignIn(fs.files, HOME, SHARED);
    fs.store.delete(theirs);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.store.has(theirs)).toBe(false);
    expect(fs.store.has(ours)).toBe(false);
    expect(fs.store.has(`${HOME}/.synced`)).toBe(false);
  });

  it("never copies an empty file either way", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "shared", 10);
    fs.put(ours, "", 20);
    await syncSignIn(fs.files, HOME, SHARED);
    expect(fs.text(theirs)).toBe("shared");

    const empty = fakeFiles();
    empty.put(theirs, "", 10);
    await syncSignIn(empty.files, HOME, SHARED);
    expect(empty.store.has(ours)).toBe(false);
  });
});

describe("syncSettings", () => {
  it("copies newer shared settings in and never hands Buzz's back", async () => {
    const fs = fakeFiles();
    fs.put(`${SHARED}/config.toml`, "a", 10);
    fs.put(`${HOME}/AGENTS.md`, "buzz", 50);
    fs.put(`${SHARED}/AGENTS.md`, "user", 40);
    await syncSettings(fs.files, HOME, SHARED);
    expect(fs.text(`${HOME}/config.toml`)).toBe("a");
    expect(fs.text(`${HOME}/AGENTS.md`)).toBe("buzz");
    expect(fs.text(`${SHARED}/AGENTS.md`)).toBe("user");
  });
});

describe("usesKeyring", () => {
  it("reads the credentials store setting", async () => {
    const fs = fakeFiles();
    expect(await usesKeyring(fs.files, SHARED)).toBe(false);
    fs.put(
      `${SHARED}/config.toml`,
      "x = 1\n  cli_auth_credentials_store = 'keyring'\n",
    );
    expect(await usesKeyring(fs.files, SHARED)).toBe(true);
    fs.put(
      `${SHARED}/config.toml`,
      '# cli_auth_credentials_store = "keyring"\n',
    );
    expect(await usesKeyring(fs.files, SHARED)).toBe(false);
  });
});

describe("signIn", () => {
  const NOW = 2_000_000_000_000;
  const LOGINS = "/data/codex-login";
  function host(fs: ReturnType<typeof fakeFiles>, write?: string) {
    const calls: string[] = [];
    let held = false;
    return {
      calls,
      host: {
        files: fs.files,
        privateFolder: async (name: string) => `/data/${name}`,
        makeFolder: async (path: string) => path,
        listEntries: async (dir: string) => [
          ...new Set(
            [...fs.store.keys()]
              .filter((p) => p.startsWith(`${dir}/`))
              .map((p) => p.slice(dir.length + 1).split("/")[0] ?? ""),
          ),
        ],
        now: () => NOW,
        lock: async () => {
          held = true;
          calls.push("lock");
          return async () => {
            held = false;
            calls.push("unlock");
          };
        },
        login: async (home: string) => {
          calls.push(
            `login ${home.startsWith(`${LOGINS}/${NOW}-`) ? "temp" : home} held=${held}`,
          );
          expect(fs.store.has(`${home}/auth.json`)).toBe(false);
          if (write === undefined) return false;
          fs.put(`${home}/auth.json`, write);
          return true;
        },
      },
    };
  }

  it("signs in a temporary home, then hands the sign-in to the shared one", async () => {
    const fs = fakeFiles();
    fs.put(`${SHARED}/config.toml`, "model = 'x'\n");
    fs.put(theirs, "old");
    fs.put(`${LOGINS}/1-crashed/auth.json`, "leftover");
    const { host: h, calls } = host(fs, "new");
    expect(await signIn(h, HOME, SHARED)).toBe(true);
    // The browser sign-in holds no lock; handing it back does.
    expect(calls).toEqual(["login temp held=false", "lock", "unlock"]);
    expect(fs.text(theirs)).toBe("new");
    expect(fs.text(ours)).toBe("new");
    expect([...fs.store.keys()].some((p) => p.includes("codex-login"))).toBe(
      false,
    );
  });

  it("keeps the shared sign-in when the user cancels", async () => {
    const fs = fakeFiles();
    fs.put(theirs, "old");
    const { host: h, calls } = host(fs);
    expect(await signIn(h, HOME, SHARED)).toBe(false);
    expect(fs.text(theirs)).toBe("old");
    expect(calls).toEqual(["login temp held=false"]);
    expect([...fs.store.keys()].some((p) => p.startsWith(LOGINS))).toBe(false);
  });

  it("leaves another sign-in that is still running", async () => {
    const fs = fakeFiles();
    const running = `${LOGINS}/${NOW - 60_000}-other/config.toml`;
    fs.put(running, "");
    const { host: h } = host(fs, "new");
    expect(await signIn(h, HOME, SHARED)).toBe(true);
    expect(fs.store.has(running)).toBe(true);
  });

  it("signs in under Buzz's own home with the keyring", async () => {
    const fs = fakeFiles();
    fs.put(`${SHARED}/config.toml`, 'cli_auth_credentials_store = "keyring"\n');
    const { host: h, calls } = host(fs, "");
    await signIn(h, HOME, SHARED);
    expect(calls).toEqual([`login ${HOME} held=false`]);
  });
});
