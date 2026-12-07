export {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  requestChatSearchInFolder,
} from "./chatSearchScope";

export const loadChatSearchControl = () => import("./ChatSearchControl");
export {
  hasChatSearchFolderRequest,
  subscribeChatSearchFolderRequest,
} from "./chatSearchScope";
