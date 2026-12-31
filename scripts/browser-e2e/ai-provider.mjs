import { createServer } from "node:http";
import { writeFile } from "node:fs/promises";

// Synthetic Responses API fixture. No external API or paid inference is involved.
const [host, portFile] = process.argv.slice(2);
const apiKey = process.env.E2E_AI_PROVIDER_KEY;
const controlToken = process.env.E2E_AI_CONTROL_TOKEN;
if (!host || !portFile || !apiKey || !controlToken) throw new Error("AI fixture configuration missing");
const calls = [];

function reply(res, status, value) {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(value));
}

async function json(req) {
  const chunks = [];
  let length = 0;
  for await (const chunk of req) {
    length += chunk.length;
    if (length > 512 * 1024) throw Error("fixture body too large");
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

function message(content) { return { type: "message", role: "assistant", content }; }
function output(text) { return { type: "output_text", text }; }

const server = createServer(async (req, res) => {
  try {
    if (req.url === "/control/state" && req.method === "GET") {
      if (req.headers.authorization !== `Bearer ${controlToken}`) return reply(res, 401, {});
      return reply(res, 200, { calls });
    }
    if (req.url !== "/v1/responses" || req.method !== "POST") return reply(res, 404, {});
    if (req.headers.authorization !== `Bearer ${apiKey}`) return reply(res, 401, {});
    const request = await json(req);
    const rag = Object.hasOwn(request, "text");
    if (request.model !== "fixture-model" || request.store !== false || request.stream !== false ||
        !Array.isArray(request.tools) || request.tools.length !== 0 || request.max_output_tokens !== 512 ||
        typeof request.safety_identifier !== "string" || !/^[0-9a-f]{64}$/.test(request.safety_identifier) ||
        !Array.isArray(request.input) || request.input.length !== 1 || request.input[0].role !== "user" ||
        request.input[0].content?.[0]?.type !== "input_text" || typeof request.instructions !== "string" ||
        Object.keys(request).sort().join(",") !== (rag ? "input,instructions,max_output_tokens,model,safety_identifier,store,stream,text,tools" : "input,instructions,max_output_tokens,model,safety_identifier,store,stream,tools")) {
      return reply(res, 400, { error: { message: "invalid fixture contract" } });
    }
    const input = JSON.parse(request.input[0].content[0].text);
    if (rag) {
      const format = request.text?.format;
      const labels = input.sources?.map((source, index) => {
        if (Object.keys(source).sort().join(",") !== "excerpt,label,page_number" ||
            typeof source.excerpt !== "string" || !Number.isInteger(source.page_number) ||
            source.label !== `S${index + 1}`) throw Error("invalid RAG source");
        return source.label;
      });
      if (typeof input.question !== "string" || !labels?.length || labels.length > 6 ||
          Object.keys(input).sort().join(",") !== "question,sources" ||
          format?.type !== "json_schema" || format.strict !== true ||
          format.schema?.additionalProperties !== false ||
          JSON.stringify(format.schema?.properties?.citations?.items?.enum) !== JSON.stringify(labels)) {
        return reply(res, 400, { error: { message: "invalid RAG contract" } });
      }
    } else if (typeof input.document_text !== "string" || typeof input.request !== "string" ||
        !Array.isArray(input.prior_turns) || Object.keys(input).sort().join(",") !== "document_text,prior_turns,request") {
      return reply(res, 400, { error: { message: "invalid text input contract" } });
    }
    calls.push({ model: request.model, instructions: request.instructions, store: request.store, stream: request.stream,
      max_output_tokens: request.max_output_tokens, tools: request.tools, safety_identifier: request.safety_identifier, input });
    const usage = { input_tokens: 18, output_tokens: 7, total_tokens: 25 };
    if (rag) {
      const result = input.question === "fixture:no-evidence"
        ? { answerable: false, answer: "", citations: [] }
        : input.question === "fixture:invalid-citation"
          ? { answerable: true, answer: "Invented source [S99].", citations: ["S99"] }
          : { answerable: true, answer: "Fixture answer [S1].", citations: ["S1"] };
      return reply(res, 200, { status: "completed", output: [message([output(JSON.stringify(result))])], usage });
    }
    if (input.request === "fixture:fail") return reply(res, 503, { error: { message: "provider-only error text" } });
    if (input.request === "fixture:malformed") {
      res.writeHead(200, { "content-type": "application/json" });
      return res.end("not JSON");
    }
    if (input.request === "fixture:refusal") return reply(res, 200, { status: "completed", output: [message([{ type: "refusal", refusal: "Fixture refusal" }])], usage });
    if (input.request === "fixture:partial") return reply(res, 200, { status: "incomplete", output: [message([output("Fixture partial answer")])], usage });
    const operation = request.instructions.startsWith("Summarize") ? "SUMMARY" : request.instructions.startsWith("Rephrase") ? "REPHRASE" : "CHAT";
    const text = `${operation}: ${input.request || input.document_text.slice(0, 80)} · history=${input.prior_turns.length}`;
    reply(res, 200, { status: "completed", output: [{ type: "reasoning", content: [{ type: "reasoning_text", text: "private fixture reasoning" }] }, message([output(text)])], usage });
  } catch {
    reply(res, 400, { error: { message: "invalid fixture request" } });
  }
});
server.listen(0, host, async () => {
  await writeFile(portFile, String(server.address().port), { mode: 0o600 });
});
