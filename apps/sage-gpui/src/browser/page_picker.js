async (ask, chosen) => {
  const isOpen = (field) => {
    try { return field.matches(':open'); } catch (_) { return false; }
  };
  if (ask !== 'read') {
    const { field, options } = globalThis.sagePicker || {};
    if (!field || !field.isConnected) return false;
    const option = options && options[chosen];
    const changes = options ? option && option.isConnected && !option.selected : field.value !== chosen;
    if (ask === 'choose' && changes) {
      if (option) option.selected = true;
      else field.value = chosen;
      field.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
      field.dispatchEvent(new Event('change', { bubbles: true }));
    }
    return isOpen(field);
  }
  let field = document.activeElement;
  let [x, y] = [0, 0];
  for (let inner = field; inner; ) {
    field = inner;
    inner = field.shadowRoot && field.shadowRoot.activeElement;
    if (!inner && field.contentDocument) {
      const frame = field.getBoundingClientRect();
      x += frame.x + field.clientLeft;
      y += frame.y + field.clientTop;
      inner = field.contentDocument.activeElement;
    }
  }
  if (!field) return null;
  const isDate = field.localName === 'input' && /^(date|datetime-local|month|week)$/.test(field.type);
  if (!isDate && field.localName !== 'select') return null;
  for (let tries = 0; isDate && !isOpen(field) && tries < 4; tries++) {
    await new Promise((resume) => setTimeout(resume, 25));
  }
  if (!isOpen(field) || getComputedStyle(field).appearance === 'base-select') return null;
  const box = field.getBoundingClientRect();
  const rect = [x + box.x, y + box.y, box.width, box.height];
  if (isDate) {
    globalThis.sagePicker = { field };
    return { rect, type: field.type, value: field.value, min: field.min, max: field.max };
  }
  const options = [...field.options].slice(0, 2000);
  globalThis.sagePicker = { field, options };
  return {
    rect,
    options: options.map((option) => {
      const group = option.parentElement.localName === 'optgroup' ? option.parentElement : null;
      return {
        label: option.label.trim().slice(0, 200),
        group: group && group.label.slice(0, 200),
        off: option.disabled || !!(group && group.disabled),
        hidden: getComputedStyle(option).display === 'none',
        selected: option.selected,
      };
    }),
  };
}
