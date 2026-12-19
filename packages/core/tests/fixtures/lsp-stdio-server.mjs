let buffer = Buffer.alloc(0);

function send(message) {
	const body = Buffer.from(JSON.stringify(message), "utf8");
	process.stdout.write(`Content-Length: ${body.length}\r\n\r\n`);
	process.stdout.write(body);
}

function reply(id, result) {
	send({ jsonrpc: "2.0", id, result });
}

const range = { start: { line: 1, character: 2 }, end: { line: 1, character: 8 } };

process.stdin.on("data", (chunk) => {
	buffer = Buffer.concat([buffer, chunk]);
	while (true) {
		const headerEnd = buffer.indexOf("\r\n\r\n");
		if (headerEnd < 0) return;
		const header = buffer.subarray(0, headerEnd).toString("latin1");
		const match = /content-length:\s*(\d+)/i.exec(header);
		if (!match) return;
		const length = Number(match[1]);
		const start = headerEnd + 4;
		if (buffer.length < start + length) return;
		const message = JSON.parse(buffer.subarray(start, start + length).toString("utf8"));
		buffer = buffer.subarray(start + length);
		handle(message);
	}
});

function handle(message) {
	switch (message.method) {
		case "initialize":
			reply(message.id, { capabilities: { definitionProvider: true } });
			return;
		case "textDocument/didOpen": {
			const uri = message.params.textDocument.uri;
			send({
				jsonrpc: "2.0",
				method: "textDocument/publishDiagnostics",
				params: {
					uri,
					diagnostics: [
						{
							range: { start: { line: 0, character: 0 }, end: { line: 0, character: 1 } },
							severity: 1,
							source: "fixture",
							message: "sample diagnostic",
						},
					],
				},
			});
			return;
		}
		case "textDocument/definition":
			reply(message.id, [{ uri: message.params.textDocument.uri, range }]);
			return;
		case "textDocument/references":
			reply(message.id, [
				{ uri: message.params.textDocument.uri, range },
				{
					uri: message.params.textDocument.uri,
					range: { start: { line: 2, character: 0 }, end: { line: 2, character: 5 } },
				},
			]);
			return;
		case "textDocument/rename":
			reply(message.id, {
				changes: { [message.params.textDocument.uri]: [{ range, newText: message.params.newName }] },
			});
			return;
		case "shutdown":
			reply(message.id, null);
			return;
		case "exit":
			process.exit(0);
			return;
		default:
			return;
	}
}
