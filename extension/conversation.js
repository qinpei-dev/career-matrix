/* Read-only preview in the selected conversation. Never fill or send. */
function conversation(options={}) {
  if (options.send || options.fill || options.confirmed || options.body) return null;
  if (location.origin !== "https://www.zhipin.com" ||
      !/^\/web\/geek\/chat\/?$/.test(location.pathname)) return null;
  const one = (node, selector) => {
    const els = [...node.querySelectorAll(selector)].filter(el => el.offsetParent !== null);
    return els.length === 1 ? els[0] : null;
  };
  const row = one(document, ".user-list .user-item.active, .user-list li.selected, .user-list li.active");
  const head = one(document, ".chat-con .chat-title, .chat-con .chat-header, .chat-con .chat-info");
  if (!row || !head) return null;
  const name = one(row, ".name, .user-name")?.innerText.trim();
  const company = one(row, ".company, .company-name")?.innerText.trim();
  if (!name || !company || !head.innerText.includes(name) || !head.innerText.includes(company)) return null;
  const history = [...document.querySelectorAll(".chat-con .message-item")].filter(el => el.offsetParent);
  const last = history.at(-1);
  if (!last || last.matches(".item-myself, .myself, .right, .self") ||
      !last.matches(".item-friend, .friend, .left, .item-other")) return null;
  const incoming = one(last,".text, .message-text")?.innerText.trim();
  const input = one(document,"#chat-input, .chat-input textarea, .chat-input[contenteditable=true]");
  if (!incoming || !input) return null;
  const current = {name, company, incoming, header:head.innerText.trim(),
    tail:history.slice(-3).map(el=>el.innerText.trim()).join("\n")};
  return current;
}
