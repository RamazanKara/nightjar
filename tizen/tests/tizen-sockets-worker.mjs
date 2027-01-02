// Dedicated Node worker_threads event loop backing the synchronous
// `tizentvwasm.SocketsManager` loopback stub (both TCP `sock_stream` and
// UDP `sock_dgram`) via SharedArrayBuffer + Atomics.

import dgram from 'node:dgram';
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
const OP_BIND = 7;
const OP_SEND_TO = 8;
const OP_RECV_FROM = 9;
const OP_SET_DROP = 10;
const OP_POLL_MANY = 11;
const OP_GET_SO_ERROR = 12;
const OP_SET_SOCKOPT = 13;

const STATE_IDLE = 0;
const STATE_REQ = 1;
const STATE_RESP = 2;
const STATE_SHUTDOWN = 3;

const KIND_TCP = 1;
const KIND_UDP = 2;
const MAX_UDP_QUEUE = 1024;

let nextFd = 1;
const sockets = new Map();
// Optional simulated UDP receive packet drop rules per source port:
// { [srcPort]: { everyN: number, burstStart: number, burstCount: number, seen: number, dropped: number } }
const dropRules = new Map();

function respond(result, errno = 0, outBytes = null, peerIp = null, peerPort = 0) {
  if (outBytes && outBytes.length > 0) {
    dataBuf.set(outBytes, 0);
    Atomics.store(ctrl, 4, outBytes.length);
  } else {
    Atomics.store(ctrl, 4, 0);
  }
  Atomics.store(ctrl, 5, result);
  Atomics.store(ctrl, 6, errno);
  if (peerIp) {
    Atomics.store(ctrl, 7, peerIp[0]);
    Atomics.store(ctrl, 8, peerIp[1]);
    Atomics.store(ctrl, 9, peerIp[2]);
    Atomics.store(ctrl, 10, peerIp[3]);
    Atomics.store(ctrl, 11, peerPort);
  }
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

function parseIpv4(addrStr) {
  const parts = String(addrStr || '127.0.0.1').split('.').map(Number);
  return parts.length === 4 ? parts : [127, 0, 0, 1];
}

function shouldDropUdp(rinfo) {
  const rule = dropRules.get(rinfo.port);
  if (!rule) return false;
  rule.seen += 1;
  if (rule.burstCount > 0 && rule.seen >= rule.burstStart && rule.seen < rule.burstStart + rule.burstCount) {
    rule.dropped += 1;
    return true;
  }
  if (rule.everyN > 0 && rule.seen % rule.everyN === 0) {
    rule.dropped += 1;
    return true;
  }
  return false;
}

function createEntry(kind, nonblocking) {
  const entry = {
    kind,
    nonblocking: Boolean(nonblocking),
    reuseAddr: false,
    connecting: false,
    connected: false,
    connectError: null,
    sock: null,
    udp: null,
    chunks: [],
    datagrams: [],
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

function ensureUdp(entry) {
  if (entry.udp) return entry.udp;
  const udp = dgram.createSocket({ type: 'udp4', reuseAddr: Boolean(entry.reuseAddr) });
  entry.udp = udp;
  udp.on('message', (msg, rinfo) => {
    if (shouldDropUdp(rinfo)) return;
    if (entry.datagrams.length >= MAX_UDP_QUEUE) {
      entry.datagrams.shift();
    }
    entry.datagrams.push({
      data: Buffer.from(msg),
      ip: parseIpv4(rinfo.address),
      port: rinfo.port,
    });
    entry.wake();
  });
  udp.on('error', (err) => {
    entry.error = err;
    entry.wake();
  });
  return udp;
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

  if (op === OP_SET_DROP) {
    const json = len > 0 ? Buffer.from(dataBuf.subarray(0, len)).toString('utf8') : '{}';
    const cfg = JSON.parse(json);
    if (cfg.clear) {
      dropRules.clear();
    } else if (cfg.port) {
      dropRules.set(cfg.port, {
        everyN: cfg.everyN || 0,
        burstStart: cfg.burstStart || 0,
        burstCount: cfg.burstCount || 0,
        seen: 0,
        dropped: 0,
      });
    }
    const summary = {};
    for (const [p, r] of dropRules.entries()) summary[p] = { seen: r.seen, dropped: r.dropped };
    const out = Buffer.from(JSON.stringify(summary), 'utf8');
    respond(out.length, 0, out);
    return;
  }

  if (op === OP_POLL_MANY) {
    const timeoutMs = arg1;
    const reqList = len > 0 ? JSON.parse(Buffer.from(dataBuf.subarray(0, len)).toString('utf8')) : [];
    const evalRevents = () => {
      let readyCount = 0;
      const revents = reqList.map(({ fd: f, events }) => {
        const e = sockets.get(f);
        if (!e) return 8; // POLLERR
        let r = 0;
        if (e.kind === KIND_UDP) {
          if ((events & 1) && (e.datagrams.length > 0 || Boolean(e.error))) r |= 1;
        } else {
          if (e.connecting) {
            // Still in progress
          } else if (e.connectError) {
            r |= 8; // POLLERR
          } else {
            if ((events & 4) && e.connected) r |= 4; // POLLOUT
            if ((events & 1) && (e.totalBytes > 0 || e.eof || Boolean(e.error))) r |= 1;
          }
        }
        if (r !== 0) readyCount++;
        return r;
      });
      return { readyCount, revents };
    };

    let check = evalRevents();
    if (check.readyCount > 0 || timeoutMs <= 0) {
      const out = Buffer.from(JSON.stringify(check.revents), 'utf8');
      respond(check.readyCount, 0, out);
      return;
    }

    await new Promise((resolve) => {
      let settled = false;
      const finish = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        const c = evalRevents();
        const out = Buffer.from(JSON.stringify(c.revents), 'utf8');
        respond(c.readyCount, 0, out);
        resolve();
      };
      const timer = setTimeout(finish, timeoutMs);
      for (const { fd: f } of reqList) {
        const e = sockets.get(f);
        if (e) e.waiters.push(finish);
      }
    });
    return;
  }

  if (op === OP_CREATE) {
    const kind = fd === KIND_UDP ? KIND_UDP : KIND_TCP;
    const nonblocking = arg1 !== 0;
    const newFd = nextFd++;
    const entry = createEntry(kind, nonblocking);
    sockets.set(newFd, entry);
    respond(newFd, 0);
    return;
  }

  const entry = sockets.get(fd);
  if (!entry) {
    respond(-1, 9);
    return;
  }

  if (op === OP_GET_SO_ERROR) {
    const err = entry.connectError || entry.error;
    respond(err ? mapNodeErrno(err) : 0, 0);
    return;
  }

  if (op === OP_SET_SOCKOPT) {
    const opt = len > 0 ? JSON.parse(Buffer.from(dataBuf.subarray(0, len)).toString('utf8')) : {};
    if (opt.option === 'so_reuseaddr') {
      entry.reuseAddr = Boolean(opt.value);
      respond(0, 0);
      return;
    }
    if (opt.option === 'ip_add_membership') {
      try {
        const udp = ensureUdp(entry);
        udp.addMembership(opt.group, opt.iface && opt.iface !== '0.0.0.0' ? opt.iface : undefined);
        respond(0, 0);
      } catch (_err) {
        respond(-1, 95);
      }
      return;
    }
    respond(0, 0);
    return;
  }

  if (op === OP_BIND) {
    if (entry.kind !== KIND_UDP) {
      respond(0, 0);
      return;
    }
    const host = len > 0 ? Buffer.from(dataBuf.subarray(0, len)).toString('utf8') : '0.0.0.0';
    const port = arg1;
    const udp = ensureUdp(entry);
    await new Promise((resolve) => {
      udp.once('listening', () => {
        respond(0, 0);
        resolve();
      });
      udp.once('error', (err) => {
        respond(-1, mapNodeErrno(err));
        resolve();
      });
      udp.bind(port, host === '0.0.0.0' ? undefined : host);
    });
    return;
  }

  if (op === OP_CONNECT) {
    const host = Buffer.from(dataBuf.subarray(0, len)).toString('utf8');
    const port = arg1;
    // Loopback test worker must never touch real LAN hosts.
    if (!host.startsWith('127.') && host !== '::1') {
      respond(-1, 111);
      return;
    }
    if (entry.nonblocking) {
      const sock = net.createConnection({ host, port });
      entry.sock = sock;
      entry.connecting = true;
      entry.connected = false;
      entry.connectError = null;
      sock.once('connect', () => {
        entry.connecting = false;
        entry.connected = true;
        entry.wake();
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
        entry.connecting = false;
        entry.eof = true;
        entry.wake();
      });
      sock.on('error', (err) => {
        entry.connecting = false;
        if (!entry.connected) entry.connectError = err;
        entry.error = err;
        entry.eof = true;
        entry.wake();
      });
      respond(-1, 115); // EINPROGRESS
      return;
    }
    await new Promise((resolve) => {
      const sock = net.createConnection({ host, port });
      entry.sock = sock;
      let settled = false;
      sock.once('connect', () => {
        entry.connected = true;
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

  if (op === OP_SEND_TO) {
    if (entry.kind !== KIND_UDP) {
      respond(-1, 9);
      return;
    }
    const udp = ensureUdp(entry);
    const ip = [
      Atomics.load(ctrl, 7),
      Atomics.load(ctrl, 8),
      Atomics.load(ctrl, 9),
      Atomics.load(ctrl, 10),
    ].join('.');
    if (!ip.startsWith('127.')) {
      respond(-1, 111);
      return;
    }
    const port = arg1;
    const payload = Buffer.from(dataBuf.subarray(0, len));
    await new Promise((resolve) => {
      udp.send(payload, port, ip, (err) => {
        if (err) respond(-1, mapNodeErrno(err));
        else respond(payload.length, 0);
        resolve();
      });
    });
    return;
  }

  if (op === OP_RECV_FROM) {
    if (entry.kind !== KIND_UDP) {
      respond(-1, 9);
      return;
    }
    const maxLen = Math.min(arg1, dataBuf.byteLength);
    if (entry.datagrams.length > 0) {
      const pkt = entry.datagrams.shift();
      const slice = pkt.data.length > maxLen ? pkt.data.subarray(0, maxLen) : pkt.data;
      respond(slice.length, 0, slice, pkt.ip, pkt.port);
      return;
    }
    if (entry.nonblocking) {
      respond(-1, 11); // EAGAIN
      return;
    }
    await new Promise((resolve) => {
      const timer = setTimeout(() => {
        respond(-1, 11);
        resolve();
      }, 100);
      entry.waiters.push(() => {
        clearTimeout(timer);
        if (entry.datagrams.length > 0) {
          const pkt = entry.datagrams.shift();
          const slice = pkt.data.length > maxLen ? pkt.data.subarray(0, maxLen) : pkt.data;
          respond(slice.length, 0, slice, pkt.ip, pkt.port);
        } else {
          respond(-1, 11);
        }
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
    if (entry.nonblocking) {
      respond(-1, 11); // EAGAIN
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
    const ready =
      entry.kind === KIND_UDP
        ? entry.datagrams.length > 0 || Boolean(entry.error)
        : entry.totalBytes > 0 || entry.eof || Boolean(entry.error);
    if (ready) {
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
    if (entry.sock) entry.sock.destroy();
    if (entry.udp) {
      try {
        entry.udp.close();
      } catch {}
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
      if (entry.udp) {
        try {
          entry.udp.close();
        } catch {}
      }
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
