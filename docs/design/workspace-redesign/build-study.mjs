import {build} from "../../../frontend/node_modules/esbuild/lib/main.js";
import {readFile} from "node:fs/promises";
import {fileURLToPath} from "node:url";
import path from "node:path";
const directory=fileURLToPath(new URL(".",import.meta.url));
await build({absWorkingDir:directory,entryPoints:["workspace.js"],outfile:"study-build.js",bundle:true,minify:true,
  nodePaths:[path.resolve(directory,"../../../frontend/node_modules")],jsx:"automatic",define:{"process.env.NODE_ENV":'"production"'},
  plugins:[{name:"local-study-assets",setup(builder){
    builder.onLoad({filter:/frontend[\\/]src[\\/].*\.tsx?$/},async ({path:filename})=>({
      contents:(await readFile(filename,"utf8")).replaceAll("/branding/","../../../frontend/public/branding/"),
      loader:filename.endsWith("tsx")?"tsx":"ts"
    }));
  }}]});
