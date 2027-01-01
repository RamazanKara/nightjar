// Dedicated Node worker_threads event loop backing the synchronous
// `tizentvwasm.SocketsManager` loopback stub via SharedArrayBuffer + Atomics.waitAsync.

import net from 'node:net';
import { parentPort, workerData } from 'node:worker_threads';

const { sab } = workerData;
const ctrl = new Int32Array(sab, 0, 16);
const dataBuf = new Uint8Array(sab, 64);

const OP_CREATE = 1;
const OP_CONNECT = 2;
const OP_SEND = 3;
const OP_RECV = 4;
const OP_POLL = 5;
const OP_CLOSE = 6;

const STATE_IDLE = 0;
const STATE_REQ = 1;
const STATE_RESP = 2;
const STATE_SHUTDOWN = 3;

let nextFd = 1;
const sockets = new Map();

function respond(result, errno = 0, outBytes = null) {
  if (outBytes && outBytes.length > 0) {
    dataBuf.set(outBytes, 0);
    Atomics.store(ctrl, 4, outBytes.length);
  } else {
    Atomics.store(ctrl, 4, 0);
  }
  Atomics.store(ctrl, 5, result);
  Atomics.store(ctrl, 6, errno);
  Atomics.store(ctrl, 0, STATE_RESP);
  Atomics.notify(ctrl, 0, 1);
}

function mapNodeErrno(err) {
  const code = err && err.code;
  if (code === 'ECONNREFUSED') return 111;
  if (code === 'ECONNRESET') return 104;
  if (code === 'ETIMEDOUT') return 110;
  if (code === 'EPIPE') return 32;
  if (code === 'EAGAIN' || code === 'EWOULDBLOCK') return 11;
  return 22;
}

function createEntry() {
  const entry = {
    sock: null,
    chunks: [],
    totalBytes: 0,
    eof: false,
    error: null,
    waiters: [],
  };
  entry.wake = () => {
    const list = entry.waiters.splice(0, entry.waiters.length);
    for (const fn of list) fn();
  };
  return entry;
}

function readQueued(entry, maxLen) {
  const toRead = Math.min(maxLen, entry.totalBytes);
  const out = Buffer.allocUnsafe(toRead);
  let written = 0;
  while (written < toRead && entry.chunks.length > 0) {
    const head = entry.chunks[0];
    const take = Math.min(head.length, toRead - written);
    head.copy(out, written, 0, take);
    written += take;
    if (take === head.length) {
      entry.chunks.shift();
    } else {
      entry.chunks[0] = head.subarray(take);
    }
  }
  entry.totalBytes -= written;
  return out;
}

async function handleRequest() {
  const op = Atomics.load(ctrl, 1);
  const fd = Atomics.load(ctrl, 2);
  const arg1 = Atomics.load(ctrl, 3);
  const len = Atomics.load(ctrl, 4);

  if (op === OP_CREATE) {
    const newFd = nextFd++;
    sockets.set(newFd, createEntry());
    respond(newFd, 0);
    return;
  }

  const entry = sockets.get(fd);
  if (!entry) {
    respond(-1, 9);
    return;
  }

  if (op === OP_CONNECT) {
    const host = Buffer.from(dataBuf.subarray(0, len)).toString('utf8');
    const port = arg1;
    await new Promise((resolve) => {
      const sock = net.createConnection({ host, port });
      entry.sock = sock;
      let settled = false;
      sock.once('connect', () => {
        if (!settled) {
          settled = true;
          respond(0, 0);
          resolve();
        }
      });
      sock.on('data', (chunk) => {
        entry.chunks.push(chunk);
        entry.totalBytes += chunk.length;
        entry.wake();
      });
      sock.on('end', () => {
        entry.eof = true;
        entry.wake();
      });
      sock.on('close', () => {
        entry.eof = true;
        entry.wake();
      });
      sock.on('error', (err) => {
        entry.error = err;
        entry.eof = true;
        entry.wake();
        if (!settled) {
          settled = true;
          respond(-1, mapNodeErrno(err));
          resolve();
        }
      });
    });
    return;
  }

  if (op === OP_SEND) {
    if (!entry.sock || entry.sock.destroyed) {
      respond(-1, 32);
      return;
    }
    const payload = Buffer.from(dataBuf.subarray(0, len));
    await new Promise((resolve) => {
      entry.sock.write(payload, (err) => {
        if (err) respond(-1, mapNodeErrno(err));
        else respond(payload.length, 0);
        resolve();
      });
    });
    return;
  }

  if (op === OP_RECV) {
    const maxLen = Math.min(arg1, dataBuf.byteLength);
    if (entry.totalBytes > 0) {
      const out = readQueued(entry, maxLen);
      respond(out.length, 0, out);
      return;
    }
    if (entry.error) {
      respond(-1, mapNodeErrno(entry.error));
      return;
    }
    if (entry.eof) {
      respond(0, 0);
      return;
    }
    await new Promise((resolve) => {
      const timer = setTimeout(() => {
        respond(-1, 110);
        resolve();
      }, 15_000);
      entry.waiters.push(() => {
        clearTimeout(timer);
        if (entry.totalBytes > 0) {
          const out = readQueued(entry, maxLen);
          respond(out.length, 0, out);
        } else if (entry.error) {
          respond(-1, mapNodeErrno(entry.error));
        } else {
          respond(0, 0);
        }
        resolve();
      });
    });
    return;
  }

  if (op === OP_POLL) {
    const timeoutMs = arg1;
    if (entry.totalBytes > 0 || entry.eof || entry.error) {
      respond(1, 0);
      return;
    }
    if (timeoutMs <= 0) {
      respond(0, 0);
      return;
    }
    await new Promise((resolve) => {
      const timer = setTimeout(() => {
        respond(0, 0);
        resolve();
      }, timeoutMs);
      entry.waiters.push(() => {
        clearTimeout(timer);
        respond(1, 0);
        resolve();
      });
    });
    return;
  }

  if (op === OP_CLOSE) {
    sockets.delete(fd);
    if (entry.sock) {
      entry.sock.destroy();
    }
    entry.eof = true;
    entry.wake();
    respond(0, 0);
    return;
  }

  respond(-1, 22);
}

let handling = false;
parentPort.on('message', (msg) => {
  if (msg === 'shutdown') {
    for (const entry of sockets.values()) {
      if (entry.sock) entry.sock.destroy();
    }
    sockets.clear();
    parentPort.close();
    return;
  }
  if (msg === 'req' && !handling) {
    handling = true;
    handleRequest()
      .catch((err) => {
        console.error('tizen-sockets-worker error:', err);
        respond(-1, 22);
      })
      .finally(() => {
        handling = false;
      });
  }
});

parentPort.postMessage('ready');
