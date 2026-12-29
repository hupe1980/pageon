// The value at an IndexedDB key path of a clone; `none` when there is nothing.
((none) => {
  const { hasOwn } = Object;
  const at = (value, path) => {
    if (Array.isArray(path)) {
      const all = [];
      for (const p of path) {
        const v = at(value, p);
        if (v === none) return none;
        all.push(v);
      }
      return all;
    }
    if (path === '') return value;
    for (const name of path.split('.')) {
      if (typeof value === 'string' && name === 'length') value = value.length;
      else if (value === null || typeof value !== 'object') return none;
      else if (hasOwn(value, name)) value = value[name];
      else if (globalThis.Blob && value instanceof Blob && ['size', 'type', 'name', 'lastModified'].includes(name) && name in value) value = value[name];
      else return none;
      if (value === undefined) return none;
    }
    return value;
  };
  return at;
})
