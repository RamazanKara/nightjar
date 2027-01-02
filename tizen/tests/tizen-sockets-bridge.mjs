// Synchronous `tizentvwasm.SocketsManager` loopback bridge for Node.js tests.
// Supports both TCP (`sock_stream`) and UDP (`sock_dgram`) via Node's `net` and
// `dgram` running on a dedicated worker thread synchronized with SharedArrayBuffer
// + Atomics.wait, matching Samsung's blocking Worker socket semantics.

import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Worker } from 'node:worker_threads';

const WORKER_PATH = join(dirname(fileURLToPath(import.meta.url)), 'tizen-sockets-worker.mjs');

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

function formatNetAddress(netAddr) {
  if (netAddr.family === 'af_inet') {
    return Array.from(netAddr.bytes.subarray(0, 4)).join('.');
  }
  const parts = [];
  for (let i = 0; i < 16; i += 2) {
    parts.push(((netAddr.bytes[i] << 8) | netAddr.bytes[i + 1]).toString(16));
  }
  return parts.join(':');
}

export async function createLoopbackSocketsManager() {
  const sab = new SharedArrayBuffer(256 * 1024);
  const ctrl = new Int32Array(sab, 0, 16);
  const dataBuf = new Uint8Array(sab, 64);
  const worker = new Worker(WORKER_PATH, { workerData: { sab }, execArgv: [] });
  await new Promise((resolve, reject) => {
    worker.once('message', (msg) => {
      if (msg === 'ready') resolve();
    });
    worker.once('error', reject);
    worker.once('exit', (code) => reject(new Error(`sockets worker exited early (${code})`)));
  });
  let lastErrno = 0;
  const stats = {
    created: 0,
    connected: 0,
    bound: 0,
    bytesSent: 0,
    bytesReceived: 0,
    udpSent: 0,
    udpReceived: 0,
    closed: 0,
  };

  function rpc(op, fd = 0, arg1 = 0, payload = null, peerIp = null) {
    if (payload && payload.length > 0) {
      dataBuf.set(payload, 0);
      Atomics.store(ctrl, 4, payload.length);
    } else {
      Atomics.store(ctrl, 4, 0);
    }
    if (peerIp) {
      Atomics.store(ctrl, 7, peerIp[0]);
      Atomics.store(ctrl, 8, peerIp[1]);
      Atomics.store(ctrl, 9, peerIp[2]);
      Atomics.store(ctrl, 10, peerIp[3]);
    }
    Atomics.store(ctrl, 1, op);
    Atomics.store(ctrl, 2, fd);
    Atomics.store(ctrl, 3, arg1);
    Atomics.store(ctrl, 0, STATE_REQ);
    worker.postMessage('req');

    while (Atomics.load(ctrl, 0) === STATE_REQ) {
      Atomics.wait(ctrl, 0, STATE_REQ, 100);
    }
    const res = Atomics.load(ctrl, 5);
    const errno = Atomics.load(ctrl, 6);
    const outLen = Atomics.load(ctrl, 4);
    const out = outLen > 0 ? new Uint8Array(dataBuf.slice(0, outLen)) : null;
    const outPeer = {
      family: 'af_inet',
      bytes: new Uint8Array([
        Atomics.load(ctrl, 7),
        Atomics.load(ctrl, 8),
        Atomics.load(ctrl, 9),
        Atomics.load(ctrl, 10),
      ]),
      port: Atomics.load(ctrl, 11),
    };
    Atomics.store(ctrl, 0, STATE_IDLE);
    lastErrno = errno;
    if (res < 0) {
      throw new Error(`Tizen socket error errno=${errno}`);
    }
    return { res, out, peerAddress: outPeer };
  }

  const socketsManager = {
    create(_family, type, flags) {
      stats.created += 1;
      const kind = type === 'sock_dgram' ? KIND_UDP : KIND_TCP;
      // Real Tizen SockFlags.SOCK_NONBLOCK is Linux O_NONBLOCK (2048 / 0x800).
      const nonblocking = (flags & (2048 | 1)) !== 0 ? 1 : 0;
      return rpc(OP_CREATE, kind, nonblocking).res;
    },
    bind(fd, netAddr) {
      const hostBytes = new TextEncoder().encode(formatNetAddress(netAddr));
      rpc(OP_BIND, fd, netAddr.port, hostBytes);
      stats.bound += 1;
    },
    connect(fd, netAddr) {
      const hostBytes = new TextEncoder().encode(formatNetAddress(netAddr));
      try {
        rpc(OP_CONNECT, fd, netAddr.port, hostBytes);
        stats.connected += 1;
      } catch (err) {
        if (lastErrno === 115) stats.connected += 1;
        throw err;
      }
    },
    send(fd, data, _flags) {
      const chunk = data.length > dataBuf.byteLength ? data.subarray(0, dataBuf.byteLength) : data;
      const { res } = rpc(OP_SEND, fd, 0, chunk);
      stats.bytesSent += res;
      return res;
    },
    sendTo(fd, data, _flags, netAddr) {
      const chunk = data.length > dataBuf.byteLength ? data.subarray(0, dataBuf.byteLength) : data;
      const ip = netAddr.bytes.subarray(0, 4);
      const { res } = rpc(OP_SEND_TO, fd, netAddr.port, chunk, ip);
      stats.udpSent += 1;
      stats.bytesSent += res;
      return res;
    },
    recv(fd, dest, _flags) {
      const maxLen = Math.min(dest.length, dataBuf.byteLength);
      const { res, out } = rpc(OP_RECV, fd, maxLen);
      if (res > 0 && out) {
        dest.set(out.subarray(0, res), 0);
        stats.bytesReceived += res;
      }
      return res;
    },
    recvFrom(fd, dest, _flags) {
      const maxLen = Math.min(dest.length, dataBuf.byteLength);
      const { res, out, peerAddress } = rpc(OP_RECV_FROM, fd, maxLen);
      if (res > 0 && out) {
        dest.set(out.subarray(0, res), 0);
        stats.udpReceived += 1;
        stats.bytesReceived += res;
      }
      return { bytesRead: res, peerAddress };
    },
    poll(pollFds, timeoutMs) {
      if (!pollFds || pollFds.length === 0) {
        if (timeoutMs > 0) {
          const payload = new TextEncoder().encode('[]');
          return rpc(OP_POLL_MANY, 0, timeoutMs, payload).res;
        }
        return 0;
      }
      if (pollFds.length === 1 && (pollFds[0].events === 1 || pollFds[0].events === undefined)) {
        const pfd = pollFds[0];
        const { res } = rpc(OP_POLL, pfd.fd, timeoutMs);
        if (res > 0) pfd.revents = 1; // POLLIN
        return res;
      }
      const req = pollFds.map((p) => ({ fd: p.fd, events: p.events || 1 }));
      const payload = new TextEncoder().encode(JSON.stringify(req));
      const { res, out } = rpc(OP_POLL_MANY, 0, timeoutMs, payload);
      const revents = out ? JSON.parse(new TextDecoder().decode(out)) : [];
      for (let i = 0; i < pollFds.length; i++) {
        pollFds[i].revents = revents[i] || 0;
      }
      return res;
    },
    setSockOpt(fd, level, option, value) {
      if (option === 'so_reuseaddr') {
        const payload = new TextEncoder().encode(JSON.stringify({ level, option, value: Boolean(value) }));
        rpc(OP_SET_SOCKOPT, fd, 0, payload);
      } else if (option === 'ip_add_membership' && value) {
        const g = value.multiaddr?.bytes || value.multiaddr || [224, 0, 0, 251];
        const i = value.interface?.bytes || value.interface || [0, 0, 0, 0];
        const payload = new TextEncoder().encode(
          JSON.stringify({
            level,
            option,
            group: Array.from(g).slice(0, 4).join('.'),
            iface: Array.from(i).slice(0, 4).join('.'),
          }),
        );
        rpc(OP_SET_SOCKOPT, fd, 0, payload);
      }
    },
    getSockOpt(fd, _level, option) {
      if (option === 'so_error') {
        return rpc(OP_GET_SO_ERROR, fd, 0).res;
      }
      return 0;
    },
    close(fd) {
      stats.closed += 1;
      rpc(OP_CLOSE, fd);
    },
    getErrorCode() {
      return lastErrno;
    },
  };

  function setDropPolicy(policy) {
    const bytes = new TextEncoder().encode(JSON.stringify(policy));
    const { out } = rpc(OP_SET_DROP, 0, 0, bytes);
    return out ? JSON.parse(new TextDecoder().decode(out)) : {};
  }

  async function shutdown() {
    Atomics.store(ctrl, 0, STATE_SHUTDOWN);
    worker.postMessage('shutdown');
    await worker.terminate();
  }

  return { socketsManager, stats, setDropPolicy, shutdown };
}
