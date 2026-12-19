// http-raw.mjs: send bytes the way no well-behaved client would, and say what the server did.
//
//   node tests/http-raw.mjs PORT|SOCKET_PATH [HOLD_SECONDS] < request
//
// Writes standard input to the backend as it is, then prints one word: the status code of the first response
// (`200`, `400`, …), or `closed` when the server closed the connection without answering, or `open` when it neither
// answered nor closed within HOLD_SECONDS (default 3). With HOLD_SECONDS the request is sent without waiting for an
// answer first, so a slow-header test sends half a request and holds the connection.
import net from "node:net";

const [target, holdArg] = process.argv.slice(2);
const hold = Number(holdArg || 3) * 1000;
const chunks = [];
process.stdin.on("data", (d) => chunks.push(d));
process.stdin.on("end", () => {
  const socket = /^[0-9]+$/.test(target)
    ? net.connect({ host: "127.0.0.1", port: Number(target) })
    : net.connect({ path: target });
  let got = "";
  let done = false;
  const finish = (word) => {
    if (done) return;
    done = true;
    console.log(word);
    socket.destroy();
  };
  socket.on("connect", () => socket.write(Buffer.concat(chunks)));
  socket.on("data", (d) => {
    got += d.toString("latin1");
    const line = got.split("\r\n")[0];
    const m = /^HTTP\/1\.[01] ([0-9]{3})/.exec(line);
    if (m) finish(m[1]);
  });
  socket.on("end", () => finish("closed"));
  socket.on("error", () => finish("closed"));
  setTimeout(() => finish("open"), hold);
});
