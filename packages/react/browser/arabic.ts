import type { Words } from "../src/index.ts";

const number = new Intl.NumberFormat("ar-EG").format;

/** Enough Arabic to see the components from right to left. */
export const arabic: Partial<Words> = {
  book: "احجز", cancel: "إلغاء", earlier: "السابق", later: "التالي", earlierWeek: "السابق، أسبوع", laterWeek: "التالي، أسبوع", loading: "جار التحميل", days: "الأيام", tryAgain: "حاول مرة أخرى",
  classes: (n) => `عدد الحصص: ${number(n)}`, minutes: (n) => `${number(n)} دقيقة`, placesLeft: (left, of) => `متبقي ${number(left)} من ${number(of)}`, full: "مكتمل",
  time: "الوقت", className: "الحصة", coach: "المدرب", room: "القاعة", places: "الأماكن", noClasses: "لا توجد حصص في هذا اليوم.",
  joinWaitlist: "قائمة الانتظار", waitlistOpen: "قائمة الانتظار مفتوحة", opens: (day) => `يفتح ${day}`, cancelled: "ملغاة", started: "بدأت",
  bookNamed: (name, time) => `احجز ${name}، ${time}`, joinWaitlistNamed: (name, time) => `قائمة انتظار ${name}، ${time}`,
  checking: "قيد التحقق", isChecking: (name) => `يتحقق النادي من حجزك في ${name}. لا حاجة إلى الطلب مرة أخرى.`,
  memberCard: "بطاقة العضوية", entryCode: (name) => `رمز دخول ${name}`, whoseCode: "رمز من", holdIt: "ضع الرمز أمام الماسح.", worksOffline: "لا يوجد اتصال. ما زال رمزك صالحا.",
  elsewhere: "بطاقتك على هاتف آخر", elsewhereWhy: "يعمل رمزك على هاتف واحد فقط في كل مرة.", useThisPhone: "استخدم هذا الهاتف", offline: "لا يوجد اتصال.", asItWas: (when) => `كما كان في ${when}.`,
};
