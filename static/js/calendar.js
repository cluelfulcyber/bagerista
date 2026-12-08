/*
 * Багериста: availability calendar (static/js/calendar.js)
 *
 * The month grid is rendered by the server (partials/calendar_month.html) and
 * the two date inputs `ot` / `do` are the real state of the form; the
 * calendar is only a view of them. htmx swaps in the next or previous month.
 *
 * This script lets the visitor click days: first click = first day, second
 * click = last day. A period that crosses a booked (hatched) day is refused:
 * those days get a red outline and the message under the grid says which day
 * is taken. Booked days of months that are not on screen (dates typed by
 * hand) come from GET /api/mashini/{slug}/zaetost?mesec=2026-11.
 * After a change it fires a normal `change` event on the form, so the price
 * calculator (calculator.js) asks the server for a new quote.
 */
(function () {
  "use strict";
  var MONTHS = ["януари", "февруари", "март", "април", "май", "юни", "юли", "август",
    "септември", "октомври", "ноември", "декември"];

  // "2026-10-19" -> "19 октомври"
  function label(iso) {
    var p = iso.split("-");
    return parseInt(p[2], 10) + " " + MONTHS[parseInt(p[1], 10) - 1];
  }

  // "2026-10" and "2026-12" -> ["2026-10", "2026-11", "2026-12"] (at most 4 months: 90 days)
  function monthsBetween(a, b) {
    var y = parseInt(a.slice(0, 4), 10), m = parseInt(a.slice(5, 7), 10), out = [];
    while (out.length < 4) {
      var key = y + "-" + (m < 10 ? "0" : "") + m;
      out.push(key);
      if (key >= b.slice(0, 7)) break;
      m += 1;
      if (m > 12) { m = 1; y += 1; }
    }
    return out;
  }

  function init(cal) {
    var form = cal.closest("form");
    var from = form && form.querySelector("input[name=ot]");
    var to = form && form.querySelector("input[name=do]");
    if (!from || !to) return;
    var url = cal.getAttribute("data-availability-url");
    var start = from.value, end = to.value;
    var known = {}; // booked days per month: { "2026-10": ["2026-10-19", …] }

    function days() { return Array.prototype.slice.call(cal.querySelectorAll(".cal__day[data-date]")); }

    function setMessage(text, isError) {
      var m = cal.querySelector(".cal__msg");
      if (!m) return;
      m.textContent = text;
      m.classList.toggle("cal__msg--error", isError);
    }

    // The month on screen already says which of its days are booked.
    function learn() {
      var all = days();
      if (!all.length) return;
      known[all[0].getAttribute("data-date").slice(0, 7)] = all
        .filter(function (b) { return b.classList.contains("cal__day--booked"); })
        .map(function (b) { return b.getAttribute("data-date"); });
    }

    // A month that is not on screen: ask the server (once).
    function load(month) {
      if (known[month] || !url || !window.fetch) return Promise.resolve();
      return fetch(url + "?mesec=" + month, { headers: { Accept: "application/json" } })
        .then(function (r) { return r.ok ? r.json() : { days: [] }; })
        .then(function (data) {
          known[month] = data.days
            .filter(function (d) { return d.state === "booked"; })
            .map(function (d) { return d.date; });
        });
    }

    // Booked days in [a, b] that we know of, in date order.
    function bookedIn(a, b) {
      var out = [];
      monthsBetween(a, b).forEach(function (month) {
        (known[month] || []).forEach(function (d) { if (d >= a && d <= b) out.push(d); });
      });
      return out.sort();
    }

    function paint(clash) {
      days().forEach(function (b) {
        var t = b.getAttribute("data-date"), e = end || start;
        b.classList.remove("cal__day--start", "cal__day--end", "cal__day--range", "cal__day--conflict");
        if (clash && clash.indexOf(t) >= 0) b.classList.add("cal__day--conflict");
        if (b.disabled || !start || (end && end < start)) return;
        b.setAttribute("aria-pressed", String(t >= start && t <= e));
        if (t === start) b.classList.add("cal__day--start");
        if (t === e) b.classList.add("cal__day--end");
        if (t > start && t < e) b.classList.add("cal__day--range");
      });
    }

    function clashMessage(day) {
      return "На " + label(day) + " машината е заета. Изберете период без защриховани дни.";
    }

    // Dates typed in the inputs (or sent by the server): check the whole
    // period, months off screen included, and show the result.
    function check() {
      if (start && !end) { paint([]); setMessage("Изберете последния ден.", false); return; }
      if (!start || end < start) { paint([]); return; }
      Promise.all(monthsBetween(start, end).map(load)).then(function () {
        var clash = bookedIn(start, end);
        paint(clash);
        if (clash.length) setMessage(clashMessage(clash[0]), true);
        else setMessage("Избрахте " + label(start) + " – " + label(end) + ".", false);
      });
    }

    cal.addEventListener("click", function (ev) {
      var b = ev.target.closest(".cal__day[data-date]");
      if (!b || b.disabled) return;
      var t = b.getAttribute("data-date");
      if (!start || end) {
        start = t; end = "";            // first click: a new period starts
      } else if (t < start) {
        start = t;                      // clicked before the first day: move it
      } else {
        var first = start;              // second click: the last day
        Promise.all(monthsBetween(first, t).map(load)).then(function () {
          var clash = bookedIn(first, t);
          if (clash.length) {
            paint(clash);
            setMessage(clashMessage(clash[0]), true);
            return;
          }
          end = t;
          commit();
        });
        return;
      }
      commit();
    });

    // Writes the period into the inputs and tells the calculator.
    function commit() {
      setMessage(end ? "Избрахте " + label(start) + " – " + label(end) + "." : "Изберете последния ден.", false);
      from.value = start;
      to.value = end || start;
      paint([]);
      form.dispatchEvent(new Event("change", { bubbles: true }));
    }

    // Typing a date keeps the calendar in sync; a month switched by htmx is learnt and repainted.
    form.addEventListener("change", function (ev) {
      if (ev.target === from || ev.target === to) { start = from.value; end = to.value; check(); }
    });
    cal.addEventListener("htmx:afterSwap", function () { learn(); check(); });
    learn();
    check();
  }

  document.querySelectorAll("[data-calendar]").forEach(init);
})();
