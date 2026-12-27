const fs = require('node:fs');
const path = require('node:path');

// npx puts `yaml` on PATH, not on the module search path.
const paths = process.env.PATH.split(path.delimiter);
const YAML = require(require.resolve('yaml', { paths }));
require(path.join(process.argv[2], 'parser'));
require(path.join(process.argv[2], 'test-receiver'));

const attempt = read => {
  try {
    return read();
  } catch {
    return null;
  }
};
const eemeli = yaml =>
  YAML.parseAllDocuments(yaml, { intAsBigInt: true, logLevel: 'silent' }).map(doc => {
    if (doc.errors.length) throw doc.errors[0];
    return doc.toJS();
  });
const reference = yaml => {
  const parser = new Parser(new TestReceiver());
  parser.parse(yaml);
  return parser.receiver.output().split('\n');
};
const typed = (_, value) =>
  typeof value === 'number' ? `!float ${value}` : typeof value === 'bigint' ? Number(value) : value;

const cases = JSON.parse(fs.readFileSync(0));
const results = cases.map(yaml => ({
  'eemeli yaml': attempt(() => eemeli(yaml)),
  'reference parser': attempt(() => reference(yaml)),
}));
process.stdout.write(JSON.stringify(results, typed));
