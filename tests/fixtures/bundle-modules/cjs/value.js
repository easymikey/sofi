const parts = require('./parts.js');
module.exports = () => parts.prefix + parts.suffix;

module.exports.named = () => parts.suffix;
