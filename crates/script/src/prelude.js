// Defines what scripts can use. Runs before each script.
(() => {
  const log = [];
  const show = (value) =>
    typeof value === "string" ? value : value instanceof Error ? String(value) : JSON.stringify(value);
  const write = (...values) => {
    if (log.length < 100) log.push(values.map(show).join(" ").slice(0, 2000));
  };
  globalThis.console = { log: write, info: write, warn: write, error: write, debug: write };

  // As in fetch, but the order and spelling of names are kept.
  class Headers {
    #list;
    constructor(list = []) {
      const pairs = Array.isArray(list) || list instanceof Headers ? list : Object.entries(list);
      this.#list = [...pairs].map(([name, value]) => [String(name), String(value)]);
    }
    #is = (name) => ([other]) => other.toLowerCase() === String(name).toLowerCase();
    get(name) {
      const found = this.#list.filter(this.#is(name));
      return found.length ? found.map(([, value]) => value).join(", ") : null;
    }
    has(name) {
      return this.#list.some(this.#is(name));
    }
    set(name, value) {
      const at = this.#list.findIndex(this.#is(name));
      if (at < 0) return this.append(name, value);
      this.#list[at][1] = String(value);
      const is = this.#is(name);
      this.#list = this.#list.filter((pair, index) => index <= at || !is(pair));
    }
    append(name, value) {
      this.#list.push([String(name), String(value)]);
    }
    delete(name) {
      const is = this.#is(name);
      this.#list = this.#list.filter((pair) => !is(pair));
    }
    [Symbol.iterator]() {
      return this.#list.map((pair) => [...pair])[Symbol.iterator]();
    }
  }
  globalThis.Headers = Headers;

  const parse = JSON.parse;
  const stringify = JSON.stringify;
  // Half an emoji, as is left by cutting a text, could not be read outside.
  const whole = (_, value) => (typeof value === "string" ? value.toWellFormed() : value);
  const read = (message) => message && { ...message, headers: new Headers(message.headers) };
  const plain = (message) => {
    const headers = message.headers instanceof Headers ? message.headers : new Headers(message.headers);
    const { body } = message;
    const text = body === null || body === undefined || typeof body === "string" ? body : stringify(body);
    return { ...message, headers: [...headers], body: text ?? null };
  };

  return (handler, input) => {
    let error = null;
    const { request, response } = parse(input);
    const args = response ? [read(response), read(request)] : [read(request)];
    let answer = null;
    try {
      const result = handler(...args);
      if (typeof result?.then === "function") throw new Error("async functions are not supported");
      if (result !== undefined && result !== null) {
        if (typeof result !== "object") throw new Error("return an object such as { status: 200, body: \"\" }");
        if (response) args[0] = { ...args[0], ...result };
        else answer = plain({ status: 200, ...result });
      }
    } catch (thrown) {
      error = thrown instanceof Error ? `${thrown}\n${thrown.stack ?? ""}` : show(thrown);
    }
    return stringify({ message: error === null ? plain(args[0]) : null, answer, log, error }, whole);
  };
})()
