/*
 * Багериста: catalogue filters (static/js/catalog.js)
 * The filter panel is a <details> rendered open, so it works without
 * JavaScript. On phones (below 960 px) this script folds it, so the machines
 * are visible first; „Филтри“ opens it again. Filtering itself is done by
 * htmx attributes on the form (see templates/public/catalog.html).
 */
(function () {
  "use strict";
  var filters = document.querySelector("[data-filters]");
  if (filters && window.matchMedia("(max-width: 59.99em)").matches) {
    filters.open = false;
  }
})();
