// The page of the chat example. Text is put in the page with `textContent`, so it is never read as HTML.
const byId = (id) => document.getElementById(id);
let socket = null;
let feed = null;

function show(json) {
  const message = JSON.parse(json);
  const line = document.createElement("li");
  line.textContent = `${message.from}: ${message.text}`;
  byId("log").appendChild(line);
}

function leave() {
  if (socket) socket.close();
  if (feed) feed.close();
  socket = feed = null;
  byId("log").textContent = "";
  byId("send").hidden = true;
}

byId("join").addEventListener("submit", (event) => {
  event.preventDefault();
  leave();
  const room = encodeURIComponent(byId("room").value);
  const name = encodeURIComponent(byId("name").value);
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  socket = new WebSocket(`${scheme}://${location.host}/rooms/${room}/socket?name=${name}`);
  socket.onmessage = (message) => show(message.data);
  byId("send").hidden = false;
});

byId("watch").addEventListener("click", () => {
  leave();
  feed = new EventSource(`/rooms/${encodeURIComponent(byId("room").value)}/events`);
  feed.onmessage = (message) => show(message.data);
});

byId("send").addEventListener("submit", (event) => {
  event.preventDefault();
  if (socket && socket.readyState === WebSocket.OPEN) socket.send(byId("text").value);
  byId("text").value = "";
});
