// Pass the connections to a port on to a socket: `node forward.mjs PORT SOCKET [PORT SOCKET]...`
//
// The Workers under test need GitHub's address when they start, but each test
// starts its own stand-in for GitHub later. This keeps the port in between, so
// no other program can take it. Prints the ports, since 0 takes a free one.
import { once } from "node:events";
import { connect, createServer } from "node:net";
import { pipeline } from "node:stream";

const [, , ...args] = process.argv;
const ports = [];
for (let i = 0; i < args.length; i += 2) {
  const server = createServer({ noDelay: true }, (client) => {
    const github = connect(args[i + 1]);
    // Either side may hang up, and without a stand-in there is no answer.
    pipeline(client, github, client, () => {});
  });
  server.listen(Number(args[i]), "127.0.0.1");
  await once(server, "listening");
  ports.push(server.address().port);
}
console.log(ports.join(" "));
