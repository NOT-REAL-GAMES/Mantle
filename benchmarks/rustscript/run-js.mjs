import { pathToFileURL } from 'node:url';

const { run } = await import(pathToFileURL(process.argv[2]));
console.log(await run());
