/*
 * Багериста: live price calculator (static/js/calculator.js)
 *
 * The browser does NOT compute the price. On every change of the form
 * (debounced 250 ms) this script asks the server:
 *   GET /api/mashini/{slug}/cena?ot=…&do=…&operator=1&prikachni=3,5&km=20
 * and copies the returned texts into the price slip (elements marked
 * data-q="…", rendered by partials/price_breakdown.html). Rust's
 * services::pricing::quote stays the single source of truth.
 *
 * The answer also says whether the period is free; if it crosses a booked
 * day, the request button is disabled and the slip says which day is taken.
 * Without JavaScript the „Изчисли цена“ button reloads the page instead.
 */
(function () {
  "use strict";
  var form = document.querySelector("[data-quote-form]");
  var slip = document.querySelector("[data-slip]");
  if (!form || !slip || !window.fetch) return;

  var url = form.getAttribute("data-quote-url");
  var bar = document.querySelector("[data-pricebar]");
  var submit = document.querySelector("[data-submit]");
  var button = form.querySelector("[data-quote-button]");
  var serverClash = form.querySelector("[data-clash]");
  var timer = null;
  var latest = 0; // number of the newest request; older answers are ignored

  // The live slip replaces the no-JS „Изчисли цена“ button.
  if (button) button.hidden = true;

  // The form as a query string: ot, do, operator, prikachni (comma separated), km.
  function query() {
    var p = new URLSearchParams();
    p.set("ot", form.elements.ot.value);
    p.set("do", form.elements["do"].value);
    if (form.elements.operator && form.elements.operator.checked) p.set("operator", "1");
    var ids = Array.prototype.map.call(form.querySelectorAll("input[name=prikachni]:checked"), function (c) { return c.value; });
    if (ids.length) p.set("prikachni", ids.join(","));
    p.set("km", form.elements.km.value);
    return p.toString();
  }

  function setText(key, text) {
    document.querySelectorAll('[data-q="' + key + '"]').forEach(function (el) { el.textContent = text; });
  }

  function showRow(key, on) {
    slip.querySelectorAll('[data-q-row="' + key + '"]').forEach(function (el) { el.hidden = !on; });
  }

  function problem(text) {
    var el = slip.querySelector('[data-q="problem"]');
    el.textContent = text || "";
    el.hidden = !text;
  }

  // An admin never gets the button (data-locked); everyone else only for a valid, free period.
  function allowSubmit(on) {
    if (submit && !submit.hasAttribute("data-locked")) submit.disabled = !on;
  }

  function empty(on) {
    slip.classList.toggle("slip--empty", on);
    if (bar) bar.classList.toggle("pricebar__info--empty", on);
  }

  function show(data) {
    if (serverClash) serverClash.hidden = true; // the slip now tells the current state
    if (!data.ok) {
      empty(true);
      problem(data.error);
      allowSubmit(false);
      return;
    }
    var b = data.breakdown, f = data.formatted;
    Object.keys(f).forEach(function (key) { setText(key, f[key]); });
    showRow("weekend", b.weekend_days > 0);
    showRow("discount", b.discount_cents > 0);
    showRow("operator", b.operator_cents > 0);
    showRow("transport", b.transport_cents > 0);
    empty(false);
    problem(data.available ? "" : data.conflict.message);
    allowSubmit(data.available);
  }

  function update() {
    var mine = ++latest;
    slip.classList.add("slip--busy");
    fetch(url + "?" + query(), { headers: { Accept: "application/json" } })
      .then(function (r) { return r.json(); })
      .then(function (data) {
        if (mine !== latest) return;
        slip.classList.remove("slip--busy");
        show(data);
      })
      .catch(function () {
        if (mine !== latest) return;
        slip.classList.remove("slip--busy");
        problem("Цената не се обнови. Натиснете „Изчисли цена“.");
        if (button) button.hidden = false;
      });
  }

  function schedule(ev) {
    // the address and the note do not change the price
    if (ev.target && (ev.target.name === "adres" || ev.target.name === "belezhka")) return;
    clearTimeout(timer);
    timer = setTimeout(update, 250);
  }

  form.addEventListener("input", schedule);
  form.addEventListener("change", schedule);
})();
