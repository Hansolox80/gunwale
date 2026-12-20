// A small first-party script with a bit of real work (like a typical site).
(function () {
  var list = document.createElement("ul");
  for (var i = 0; i < 200; i++) {
    var li = document.createElement("li");
    li.textContent = "Item " + i;
    list.appendChild(li);
  }
  document.querySelector("main").appendChild(list);
})();
