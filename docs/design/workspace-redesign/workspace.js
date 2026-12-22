import React from "react";
import {createRoot} from "react-dom/client";
import {App} from "../../../frontend/src/App";
import {buildDefaultQueryAst} from "../../../frontend/src/contracts";
import "../../../frontend/src/styles.css";

const now = 1797357600;
const meta = {catalog_revision:7, policy_generation:1, semantic_version:1};
const groups = ["alt.binaries.photos","alt.binaries.landscapes"].map((group_name,i) =>
  ({group_name,group_id:String(i+1),followed:true}));
const names = ["Fuji in bloom","Forest falls","Alpine aster","Last light","Forest path","Sawtooth reflection",
  "Autumn crossing","Red fox","Sandstone curves","Water lily","Pacific cliffs","Kyoto garden",
  "Forest walk","Landscape collection","Field notes"];
const files = names.map((name,i) => {
  const extension = i < 12 ? "jpg" : ["webm","zip","bin"][i-12];
  return {file_id:String(i+1),content_type:i<12?"photos":["videos","archives","unidentified"][i-12],
    group_id:String(i%3===1?2:1),display_filename:name.toLowerCase().replaceAll(" ","-")+"."+extension,
    normalized_subject:name,extension,normalized_sender:"Field Notes",known_bytes:3800000+i*120000,
    post_date_utc:now-i*3600,completeness:"structurally_complete",availability:"available"};
});
const hidden = [{...files[0],file_id:"90",display_filename:"earlier-edition.jpg"}];
const collections = [
  ["80","Field collection",[1,2,3,4,5,6]],
  ["81","Forest trails and gardens",[2,5,7,10,12]],
  ["82","Pacific coast at dusk",[4,9,11]],
  ["83","Wildlife and wildflowers",[3,8,10]],
  ["84","Forest walk",[13]],["85","Landscape collection",[14]],["86","Field notes",[15]]
];
function inSet(file,id) {
  return collections.find(([key])=>key===id)?.[2].includes(Number(file.file_id));
}
const providers = [{endpoint_id:"1",name:"Local provider",host:"news.example.invalid",port:563,tls_mode:"implicit_tls",
  role:"primary",max_connections:4,has_credentials:false,credentials_locked:false}];
const switches = ["offline_mode","pause_all"].map(switch_key=>({switch_key,enabled:false,updated_at_utc:now}));
const limits = {max_connections_per_provider:4,prefetch_window:2,batch_size:100,max_concurrent_downloads:2};
const profile = {profile_name:"balanced",effective_limits:limits,custom_limits:null};
const cache = {payload_entries:2,payload_bytes:8400000,payload_budget_bytes:100000000,
  thumbnail_entries:11,thumbnail_bytes:60000,thumbnail_budget_bytes:10000000};
const copies = [{local_copy_id:"20",file_id:"3",managed_rel_path:"photos/alpine-aster.jpg",byte_size:4040000,
  blake3_hex:"f".repeat(64),state:"verified",verified_at_utc:now}];
const ast = JSON.stringify(buildDefaultQueryAst());
const searches = [{search_id:1,name:"Field photos",presentation:"grid",query_ast_json:ast}];
const bookmarks = [{bookmark_id:1,target_kind:"file",target_id:"3",label:"Alpine aster",note:"Field notes"}];
const scopes = [{scope_id:1,name:"Photo review",query_ast_json:ast,last_reviewed_revision:5,new_since_reviewed_count:2}];
const rules = [{rule_id:1,axis:"protect",target_kind:"logical_file",target_id:3,predicate_json:null,enabled:true,rule_revision:1}];
const receipts = [{receipt_id:1,tier:"tier_a",rel_path:"backup/settings.json",byte_size:2048,blake3_hex:"c".repeat(64),
  schema_version:1,created_at_utc:now}];
const jobs = [];
let id = 180;
function addJob(kind,state="queued") {
  const job = {job_id:String(++id),kind,state,attempts:state==="queued"?0:1,max_attempts:3,created_at_utc:now,
    updated_at_utc:now,progress_done:state==="running"?62:0,progress_total:state==="running"?100:null,
    last_error:state==="failed"?"Provider read failed":null};
  jobs.unshift(job);
  return job;
}
addJob("file_download","failed");addJob("header_crawl","paused");addJob("header_crawl","running");addJob("file_download","running");
function transition(jobId,state) {
  const job = jobs.find(row=>row.job_id===jobId);
  job.state=state;
  return {changed:true,job};
}
function attribute(file,key) {
  const fields={filename:"display_filename",sender:"normalized_sender",subject:"normalized_subject",
    size_bytes:"known_bytes",group:"group_id"};
  return file[fields[key]||key];
}
function matches(file,expr) {
  if (!expr) return true;
  if (expr.node==="and") return expr.value.every(part=>matches(file,part));
  if (expr.node==="or") return expr.value.some(part=>matches(file,part));
  if (expr.node==="not") return !matches(file,expr.value);
  const value=attribute(file,expr.value.field);
  if(expr.value.op==="is_unknown") return value==null;
  if(expr.value.op==="gte_i64") return value!=null && value>=expr.value.value;
  if(expr.value.op==="lte_i64") return value!=null && value<=expr.value.value;
  if(expr.value.op==="contains") return String(value).toLowerCase().includes(String(expr.value.value).toLowerCase());
  return String(value)===String(expr.value.value);
}
function catalog({ast,search_phrase,branch}) {
  const rows=files.filter(f=>f.content_type===ast.content_type && !hidden.some(h=>h.file_id===f.file_id) &&
    (ast.scope.scope!=="group"||f.group_id===ast.scope.value) &&
    (ast.scope.scope!=="set"||inSet(f,ast.scope.value)) &&
    (!search_phrase||f.display_filename.includes(search_phrase.toLowerCase())) &&
    matches(f,ast.member_selector)&&matches(f,branch));
  const sort=ast.sort_keys[0];
  rows.sort((a,b)=>String(attribute(a,sort.field)).localeCompare(String(attribute(b,sort.field)),undefined,{numeric:true})*(sort.direction==="asc"?1:-1));
  const items=ast.projection==="files"?rows:collections.flatMap(([set_id,title])=>{
    const matching_count=rows.filter(f=>inSet(f,set_id)).length;
    const eligible_count=files.filter(f=>inSet(f,set_id)&&!hidden.some(h=>h.file_id===f.file_id)).length;
    return matching_count?[{set_id,title,content_type:ast.content_type,set_tag:"Field Notes",eligible_count,
      total_authorized_count:eligible_count,matching_count}]:[];
  });
  const hierarchy=ast.hierarchy_keys.map(key=>{
    const counts=new Map();
    for(const row of rows){const value=attribute(row,key);counts.set(value,(counts.get(value)||0)+1);}
    return {key,buckets:[...counts].map(([value,count])=>({value,count}))};
  });
  return {items:items.slice(0,ast.page_size),hierarchy,meta,next_cursor:null,total_distinct:items.length};
}
const archive=id=>({file_id:id,entries:[{entry_id:1,file_id:id,format:"zip",member_path:"landscape.jpg",
  uncompressed_bytes:4040000,compressed_bytes:4000000,encrypted:false,observed_at_utc:now}]});
const diagnostics={root_path:"Private data",root_uuid:"sample-volume",volume_total_bytes:256e9,volume_free_bytes:160e9,
  catalog_db_bytes:8000000,catalog_wal_bytes:1024,catalog_shm_bytes:0,downloads_bytes:4040000,cache_dir_bytes:8460000,
  media_memory_cache_bytes:0,staging_bytes:0,backups_bytes:2048,scratch_bytes:0,logs_bytes:12000,sqlite_page_size:4096,
  sqlite_page_count:1954,sqlite_freelist_count:3,dbstat_allocated_bytes:8e6,article_count:120,file_count:15,estimated_bytes_per_article:400};
function remove(list,key,value){const index=list.findIndex(row=>row[key]===value);if(index<0)return false;list.splice(index,1);return true;}
const fixture={
  getAuthStatus:()=>({authenticated:true,mode:"docker"}),setCsrfToken:()=>{},logout:()=>({status:"ok"}),login:()=>({}),
  queryCatalog:catalog,listProviders:()=>({providers}),listGroups:()=>({groups}),listAutomationSwitches:()=>({switches}),
  listHiddenFiles:()=>({files:hidden}),listJobs:()=>({jobs}),listDownloads:()=>({jobs:jobs.filter(j=>j.kind==="file_download"),local_copies:copies}),
  enqueueDownload:()=>({jobs:[addJob("file_download")]}),enqueueJob:req=>addJob(req.kind),pauseJob:id=>transition(id,"paused"),
  resumeJob:id=>transition(id,"running"),cancelJob:id=>transition(id,"cancelled"),getCacheStats:()=>cache,
  listSetMembers:(set_id,type)=>({set_id,members:files.filter(f=>f.content_type===type&&inSet(f,set_id)&&!hidden.some(h=>h.file_id===f.file_id)).map((f,i)=>({...f,set_id,membership_id:String(i+100),ordinal:i+1}))}),
  listSavedSearches:()=>({searches}),listBookmarks:()=>({bookmarks}),listVirtualScopes:()=>({scopes}),
  createBookmark:b=>{const existing=bookmarks.find(row=>row.target_id===b.target_id&&row.target_kind===b.target_kind);
    if(existing)return {bookmark:Object.assign(existing,b)};
    const bookmark={...b,bookmark_id:++id};bookmarks.push(bookmark);return {bookmark};},
  createSavedSearch:(name,ast,presentation)=>{const search={search_id:++id,name,presentation,query_ast_json:JSON.stringify(ast)};searches.push(search);return {search};},
  createVirtualScope:(name,ast)=>{const scope={scope_id:++id,name,query_ast_json:JSON.stringify(ast),new_since_reviewed_count:0,last_reviewed_revision:7};scopes.push(scope);return {scope};},
  deleteBookmark:key=>({deleted:remove(bookmarks,"bookmark_id",key)}),deleteSavedSearch:key=>({deleted:remove(searches,"search_id",key)}),
  markVirtualScopeReviewed:key=>({scope:Object.assign(scopes.find(s=>s.scope_id===key),{last_reviewed_revision:meta.catalog_revision,new_since_reviewed_count:0})}),
  listPolicies:()=>({rules,exceptions:[]}),listDecisionEvidence:()=>({events:[{event_id:1,policy_version:1,trigger:"protection",scope_id:"3",reason:"Matched file protection rule",recorded_at_utc:now}]}),
  listProviderStats:()=>({providers:providers.map(p=>({...p,epoch_count:2,location_count:120,unscanned_or_partial_ranges:1,unresolved_ranges:0,pruned_ranges:0}))}),
  getProfileSettings:()=>profile,updateProfileSettings:p=>Object.assign(profile,p,{effective_limits:p.custom_limits||limits}),
  setAutomationSwitch:(key,enabled)=>({switch:Object.assign(switches.find(s=>s.switch_key===key),{enabled,updated_at_utc:now})}),
  getStorageDiagnostics:()=>diagnostics,listBackups:()=>({receipts}),listArchiveEntries:archive,inspectArchive:archive,
  createGroup:p=>{let group=groups.find(g=>g.group_name===p.group_name);if(!group){group={group_id:String(++id),group_name:p.group_name,followed:true};groups.push(group);}return {group,epoch_id:"1"};},
  createSelection:()=>({manifest_id:"77",digest_hex:"d".repeat(64),meta}),enqueueManifestDownload:()=>({jobs:[addJob("file_download")]}),
  hideFile:key=>{hidden.push(files.find(f=>f.file_id===key));return {file_id:key,hidden:true};},
  unhideFile:key=>({file_id:key,hidden:!remove(hidden,"file_id",key)})
};
// All application calls terminate here, including operations that lack a simulation.
const client=new Proxy(fixture,{get(target,key){
  if(key==="mediaUrl"||key==="thumbnailUrl")return id=>{
    if(key==="mediaUrl"&&id==="13")return "media/forest-walk.webm";
    if(Number(id)>12 || (key==="thumbnailUrl"&&id==="6"))return "data:,";
    return "media/"+(Number(id)-1)+".jpg";
  };
  return async (...args)=>{
    if(!(key in target))throw Error("This operation requires a connected installation. This is a local design study.");
    return structuredClone(target[key](...args));
  };
}});
createRoot(document.getElementById("root")).render(React.createElement(App,{client}));
